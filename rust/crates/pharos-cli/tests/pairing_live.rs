//! Native one-Mac ordinary CLI/API pairing proof. Owned temporary profiles and
//! controlled Session handlers; this is not physical/provider acceptance.
use pharos_http::{
    AppState, EventBus, FakeSessionService, RealOptions, build_real_app_state,
    machine_mesh::start_machine_mesh,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::Arc,
};
const TOKEN: &str = "owned-pairing-fixture-token";
fn private_file(path: &Path, body: &[u8]) {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(body).unwrap();
    file.sync_all().unwrap();
}
fn safe_activation_error(body: &[u8]) -> &'static str {
    let Ok(value)=serde_json::from_slice::<Value>(body) else { return "unknown" };
    match value.pointer("/error/message").and_then(Value::as_str) {
        Some("machine mesh activation unavailable; inspect runtime status before retrying") => "mesh_runtime_unavailable",
        Some("machine mesh identity unavailable") => "identity_unavailable",
        Some("paired machine records unavailable") => "peer_records_unavailable",
        Some("machine mesh controller is closed") => "controller_closed",
        Some("mesh activation outcome unverified; inspect status") => "activation_task_unverified",
        Some("machine identity changed during activation") | Some("paired machines changed during activation") | Some("machine configuration changed during activation; reconcile explicitly") => "configuration_changed",
        _ => "unknown",
    }
}
fn safe_cli_phase(args: &[String]) -> &'static str {
    match (args.first().map(String::as_str), args.get(1).map(String::as_str)) {
        (Some("pairing"), Some("activate")) => "pairing_activate",
        (Some("pairing"), Some("invite")) => "pairing_invite",
        (Some("pairing"), Some("join")) => "pairing_join",
        (Some("pairing"), Some("publish")) => "pairing_publish",
        (Some("pairing"), Some("route")) => "pairing_route",
        (Some("machine"), Some("discover")) => "machine_discover",
        (Some("session"), Some("get")) => "session_get",
        (Some("session"), Some("send")) => "session_send",
        _ => "other",
    }
}
fn safe_cli_error(stderr: &[u8]) -> &'static str {
    let Ok(stderr) = std::str::from_utf8(stderr) else { return "unknown" };
    for line in stderr.lines() {
        let line = line.strip_prefix("error: ").or_else(|| line.strip_prefix("pharos: ")).unwrap_or(line);
        for (prefix, class) in [("HTTP 401:", "http_401"), ("HTTP 403:", "http_403"), ("HTTP 404:", "http_404"), ("HTTP 409:", "http_409"), ("HTTP 500:", "http_500"), ("HTTP 503:", "http_503")] { if line.starts_with(prefix) { return class; } }
        if line.starts_with("HTTP ") && line.as_bytes().get(5..8).is_some_and(|s| s.iter().all(u8::is_ascii_digit)) { return "http_other"; }
        if let Some(detail) = line.strip_prefix("HTTP transport failed (").and_then(|s| s.split_once(')').map(|(detail, _)| detail)) {
            let mut pieces=detail.split('/');
            return match (pieces.next(),pieces.next()) {
                (Some("ConnectionFailed"),Some("ConnectionRefused")) => "transport_connection_refused",
                (Some("ConnectionFailed"),Some("TimedOut")) => "transport_connection_timeout",
                (Some("ConnectionFailed"),_) => "transport_connection_failed",
                (Some("Io"),Some("ConnectionReset")) => "transport_io_reset",
                (Some("Io"),Some("ConnectionAborted")) => "transport_io_aborted",
                (Some("Io"),Some("InvalidInput")) => "transport_io_invalid_input",
                (Some("Io"),Some("WouldBlock")) => "transport_io_would_block",
                (Some("Io"),Some("UnexpectedEof")) => "transport_io_eof",
                (Some("Io"),Some("TimedOut")) => "transport_io_timeout",
                (Some("Io"),Some("BrokenPipe")) => "transport_io_broken_pipe",
                (Some("Io"),_) => "transport_io_other",
                (Some("BadStatus"),_) | (Some("BadHeader"),_) => "transport_http_framing",
                (Some("Dns"),_) => "transport_dns",
                _ => "http_transport_other",
            };
        }
        if line == "invalid API response; inspect owner state before retrying an action" { return "invalid_response"; }
    }
    "unknown"
}
#[test]
fn safe_diagnostic_excludes_untrusted_data() {
    assert_eq!(safe_cli_phase(&["pairing".into(), "activate".into(), "secret".into()]), "pairing_activate");
    assert_eq!(safe_cli_phase(&["private-token".into()]), "other");
    assert_eq!(safe_cli_error(b"private-token /private/path"), "unknown");
    assert_eq!(safe_activation_error(br#"{"error":{"message":"private-token /private/path"}}"#), "unknown");
    assert_eq!(safe_activation_error(br#"{"error":{"message":"machine mesh activation unavailable; inspect runtime status before retrying"}}"#), "mesh_runtime_unavailable");
    assert_eq!(safe_cli_error(b"error: HTTP 503: unavailable"), "http_503");
    assert_eq!(safe_cli_error(b"error: HTTP transport failed (ConnectionFailed/ConnectionRefused/os:61); action outcome is unknown."), "transport_connection_refused");
    assert_eq!(safe_cli_error(b"error: HTTP transport failed (Io/InvalidInput); action outcome is unknown."), "transport_io_invalid_input");
    assert_eq!(safe_cli_error(b"error: HTTP transport failed (Io/private-payload); action outcome is unknown."), "transport_io_other");
    assert_eq!(safe_cli_error(b"error: HTTP transport failed (secret-token); action outcome is unknown."), "http_transport_other");
}
async fn cli(base: &str, token: &Path, home: &Path, args: &[&str]) -> Output {
    let base = base.to_owned();
    let token = token.to_owned();
    let home = home.to_owned();
    let args: Vec<_> = args.iter().map(|s| s.to_string()).collect();
    tokio::task::spawn_blocking(move || {
        let phase = safe_cli_phase(&args);
        let binary = match std::env::var_os("PHAROS_PAIRING_TEST_CLI") {
            Some(path) => {
                let path = std::path::PathBuf::from(path);
                assert!(path.is_absolute() && path.is_file(), "PHAROS_PAIRING_TEST_CLI must be an absolute regular file");
                path
            }
            None => std::path::PathBuf::from(env!("CARGO_BIN_EXE_pharos")),
        };
        let output = Command::new(binary)
            .env_clear()
            .env("HOME", home)
            .args(args)
            .args([
                "--base-url",
                &base,
                "--owner-token-file",
                token.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        if !output.status.success() {
            eprintln!("pairing_cli_failure phase={phase} exit={:?} class={}", output.status.code(), safe_cli_error(&output.stderr));
        }
        output
    })
    .await
    .unwrap()
}
fn ok_json(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "CLI failed (response bodies omitted)"
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
async fn server(
    state: &AppState,
) -> (
    String,
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = pharos_daemon::api_router_with_token(
        state.clone(),
        Some(pharos_daemon::AuthToken::new(TOKEN).unwrap()),
    ).layer(axum::middleware::from_fn(|request: axum::extract::Request, next: axum::middleware::Next| async move {
        let observe=request.uri().path()=="/api/v1/pairing/activate";
        let response=next.run(request).await;
        if !observe || response.status().is_success() {return response;}
        let (parts,body)=response.into_parts();
        match axum::body::to_bytes(body,65536).await {
            Ok(bytes) => {
                eprintln!("fixture_pairing_activation status={} class={}",parts.status.as_u16(),safe_activation_error(&bytes));
                axum::response::Response::from_parts(parts,axum::body::Body::from(bytes))
            },
            Err(_) => {
                eprintln!("fixture_pairing_activation status={} class=unreadable",parts.status.as_u16());
                axum::response::Response::from_parts(parts,axum::body::Body::empty())
            },
        }
    }));
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let handle = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}"), stop, handle)
}
async fn state(root: &Path) -> AppState {
    let mut state = build_real_app_state(RealOptions::new(root)).unwrap();
    // A controlled provider fixture must not inventory unrelated user Sessions.
    state.hosts.set_discovery_root(root);
    state.hosts.set_agent_override("local", vec![]);
    state.sessions = Arc::new(FakeSessionService::new(EventBus::new(32)));
    assert!(
        start_machine_mesh(&mut state, &root.join("mesh"))
            .await
            .unwrap()
            .is_none()
    );
    state
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_cli_pairing_activates_existing_consumers_and_revokes_removed_routes() {
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("a");
    let b = root.path().join("b");
    let sa = state(&a).await;
    let sb = state(&b).await;
    let ca = sa.machine_mesh_controller().unwrap();
    let cb = sb.machine_mesh_controller().unwrap();
    let owner = sb.hosts.get_host("local").unwrap().host_id;
    let target = sb
        .sessions
        .create_session(serde_json::from_value(json!({"workspacePath":b,"hostId":owner})).unwrap())
        .await
        .unwrap();
    let token = root.path().join("owner-token");
    private_file(&token, TOKEN.as_bytes());
    let (ua, stop_a, server_a) = server(&sa).await;
    let (ub, stop_b, server_b) = server(&sb).await;
    let invitation = root.path().join("invitation.json");
    let accepted = root.path().join("accepted.json");
    let receipt = root.path().join("receipt.json");
    assert_eq!(
        ok_json(&cli(&ua, &token, root.path(), &["pairing", "status"]).await)["state"],
        "unbound"
    );
    ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["pairing", "invite", "--out", invitation.to_str().unwrap()],
        )
        .await,
    );
    let initial = ca.status().await;
    let joined = cli(
        &ub,
        &token,
        root.path(),
        &[
            "pairing",
            "join",
            "--invitation-file",
            invitation.to_str().unwrap(),
            "--out",
            accepted.to_str().unwrap(),
        ],
    )
    .await;
    assert_eq!(ok_json(&joined)["runtime"]["state"], "active");
    let published = cli(
        &ua,
        &token,
        root.path(),
        &[
            "pairing",
            "publish",
            "--invitation-file",
            invitation.to_str().unwrap(),
            "--acceptance-file",
            accepted.to_str().unwrap(),
            "--out",
            receipt.to_str().unwrap(),
        ],
    )
    .await;
    assert_eq!(ok_json(&published)["runtime"]["state"], "active");
    assert_eq!(ca.status().await.endpoint_id, initial.endpoint_id);
    assert_eq!(
        ca.status()
            .await
            .transport
            .as_ref()
            .unwrap()
            .tcp_local_address,
        initial.transport.as_ref().unwrap().tcp_local_address
    );
    let nonce = read_json(&invitation)["nonceB64"]
        .as_str()
        .unwrap()
        .to_owned();
    for output in [&joined, &published] {
        assert!(!String::from_utf8_lossy(&output.stdout).contains(&nonce));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(&nonce));
        assert!(!String::from_utf8_lossy(&output.stdout).contains("signatureB64"));
    }
    let remote = format!("peer:{owner}:{}", target.session_id);
    let got = ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["session", "get", "--session", &remote],
        )
        .await,
    );
    assert_eq!(got["sessionId"], remote);
    for _ in 0..2 {
        ok_json(
            &cli(
                &ua,
                &token,
                root.path(),
                &[
                    "session",
                    "send",
                    "--session",
                    &remote,
                    "--text",
                    "PAIRING_PRODUCT_MARKER",
                    "--request-id",
                    "pairing-product-once",
                ],
            )
            .await,
        );
    }
    let history = ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["session", "history", "--session", &remote],
        )
        .await,
    );
    assert!(history.to_string().contains("PAIRING_PRODUCT_MARKER"));
    assert_eq!(
        sb.sessions
            .list_history(&target.session_id)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(sa.sessions.get_session(&target.session_id).await.is_err());
    let inventory = ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["machine", "sessions", "--machine", &owner],
        )
        .await,
    );
    assert!(inventory.to_string().contains(&target.session_id));
    let after_traffic = ca.status().await;
    assert_eq!(
        after_traffic
            .transport
            .as_ref()
            .unwrap()
            .tcp_outbound_attempts,
        0
    );
    assert!(
        after_traffic
            .transport
            .as_ref()
            .unwrap()
            .iroh_outbound_completions
            > 0
    );
    // Explicit product route changes reuse the paired owner/endpoint and the
    // same durable idempotency receipt, without a second Session registry.
    let identity_before = std::fs::read(a.join("mesh/node-identity.json")).unwrap();
    let peers_before = read_json(&a.join("mesh/peers.json"));
    let configured = ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["pairing", "route", "--machine", &owner],
        )
        .await,
    );
    assert_eq!(configured["route"]["transport"], "iroh");
    let denied = reqwest::Client::new()
        .post(format!("{ua}/api/v1/pairing/route"))
        .bearer_auth("unrelated-member-token")
        .json(
            &json!({"machineId":owner,"route":{"transport":"tcp","host":"127.0.0.1","port":12345}}),
        )
        .send()
        .await
        .unwrap();
    assert!(denied.status().is_client_error());
    assert_eq!(read_json(&a.join("mesh/peers.json")), peers_before);
    let invalid = reqwest::Client::new()
        .post(format!("{ua}/api/v1/pairing/route"))
        .bearer_auth(TOKEN)
        .json(&json!({"machineId":owner,"route":{"transport":"iroh","host":"must-not-be-ignored"}}))
        .send()
        .await
        .unwrap();
    assert!(invalid.status().is_client_error());
    assert_eq!(read_json(&a.join("mesh/peers.json")), peers_before);
    let port = cb
        .status()
        .await
        .transport
        .unwrap()
        .tcp_local_address
        .unwrap()
        .port()
        .to_string();
    let selected = ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &[
                "pairing",
                "route",
                "--machine",
                &owner,
                "--transport",
                "tcp",
                "--host",
                "127.0.0.1",
                "--port",
                &port,
            ],
        )
        .await,
    );
    assert_eq!(selected["route"]["transport"], "tcp");
    assert_eq!(selected["runtime"]["state"], "active");
    let configured = ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["pairing", "route", "--machine", &owner],
        )
        .await,
    );
    assert_eq!(configured["route"], selected["route"]);
    for field in ["deviceId", "endpointId", "roles", "displayName"] {
        assert_eq!(
            read_json(&a.join("mesh/peers.json"))[0][field],
            peers_before[0][field]
        );
    }
    for _ in 0..2 {
        ok_json(
            &cli(
                &ua,
                &token,
                root.path(),
                &[
                    "session",
                    "send",
                    "--session",
                    &remote,
                    "--text",
                    "PAIRING_TCP_MARKER",
                    "--request-id",
                    "pairing-tcp-once",
                ],
            )
            .await,
        );
    }
    assert_eq!(
        sb.sessions
            .list_history(&target.session_id)
            .await
            .unwrap()
            .len(),
        2
    );
    assert!(sa.sessions.get_session(&target.session_id).await.is_err());
    let after_tcp = ca.status().await;
    assert!(
        after_tcp
            .transport
            .as_ref()
            .unwrap()
            .tcp_outbound_completions
            > 0
    );
    assert_eq!(
        after_tcp
            .transport
            .as_ref()
            .unwrap()
            .iroh_outbound_completions,
        after_traffic
            .transport
            .as_ref()
            .unwrap()
            .iroh_outbound_completions
    );
    assert_eq!(after_tcp.endpoint_id, initial.endpoint_id);
    assert_eq!(
        after_tcp.transport.as_ref().unwrap().tcp_local_address,
        initial.transport.as_ref().unwrap().tcp_local_address
    );
    ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &[
                "pairing",
                "route",
                "--machine",
                &owner,
                "--transport",
                "iroh",
            ],
        )
        .await,
    );
    // Replay across transports must find the original receipt, not execute twice.
    ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &[
                "session",
                "send",
                "--session",
                &remote,
                "--text",
                "PAIRING_TCP_MARKER",
                "--request-id",
                "pairing-tcp-once",
            ],
        )
        .await,
    );
    assert_eq!(
        sb.sessions
            .list_history(&target.session_id)
            .await
            .unwrap()
            .len(),
        2
    );
    let after_restored = ca.status().await;
    assert!(
        after_restored
            .transport
            .as_ref()
            .unwrap()
            .iroh_outbound_completions
            > after_tcp
                .transport
                .as_ref()
                .unwrap()
                .iroh_outbound_completions
    );
    assert_eq!(
        std::fs::read(a.join("mesh/node-identity.json")).unwrap(),
        identity_before
    );
    // The existing API server/worker state clones must see removal without
    // rebuilding a router. Controlled file removal is a fixture, not a revoke CLI.
    std::fs::write(a.join("mesh/peers.json"), b"[]").unwrap();
    assert_eq!(
        ok_json(&cli(&ua, &token, root.path(), &["pairing", "activate"]).await)["state"],
        "active"
    );
    assert!(
        !cli(
            &ua,
            &token,
            root.path(),
            &["session", "get", "--session", &remote]
        )
        .await
        .status
        .success()
    );
    assert!(sa.hosts.get_host(&owner).is_err());
    assert!(
        !cli(
            &ua,
            &token,
            root.path(),
            &[
                "pairing",
                "route",
                "--machine",
                &owner,
                "--transport",
                "tcp",
                "--host",
                "127.0.0.1",
                "--port",
                &port
            ]
        )
        .await
        .status
        .success()
    );
    assert_eq!(read_json(&a.join("mesh/peers.json")), json!([]));
    assert_eq!(ca.status().await.state, "active");
    if let Some(export) = std::env::var_os("PHAROS_PAIRING_EVIDENCE_DIR") {
        let export = PathBuf::from(export);
        std::fs::create_dir_all(&export).unwrap();
        private_file(&export.join("pairing-product-proof.json"),&serde_json::to_vec_pretty(&json!({"owner":owner,"session":remote,"initialRuntime":initial,"callerAfterPairing":read_json(&receipt)["runtime"],"callerAfterTraffic":after_traffic,"joinRuntime":read_json(&accepted)["runtime"],"history":history,"inventory":inventory,"callerAfterTcp":after_tcp,"callerAfterIrohRestored":after_restored,"providerTurns":2,"automaticReplay":false,"physicalMachines":1,"provider":"controlled FakeSessionService"})).unwrap());
    }
    ca.shutdown().await.unwrap();
    cb.shutdown().await.unwrap();
    assert_eq!(ca.status().await.state, "closed");
    assert!(ca.activate().await.is_err());
    stop_a.send(()).unwrap();
    stop_b.send(()).unwrap();
    server_a.await.unwrap();
    server_b.await.unwrap();
}

#[tokio::test]
async fn dropping_activation_waiter_does_not_cancel_or_leak_the_owned_endpoint() {
    let root = tempfile::tempdir().unwrap();
    let state = state(root.path()).await;
    let controller = state.machine_mesh_controller().unwrap();
    // Current-thread runtime: the owned task cannot finish in this first poll.
    let started = std::time::Instant::now();
    let mut waiter = Box::pin(controller.activate());
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(std::future::Future::poll(waiter.as_mut(), &mut context).is_pending());
    drop(waiter);
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if controller.status().await.state == "active" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    eprintln!(
        "cancelled-waiter endpoint activation observed after{}ms; bound30s",
        started.elapsed().as_millis()
    );
    let before = controller.status().await;
    assert!(before.endpoint_id.is_some());
    controller.activate().await.unwrap();
    assert_eq!(controller.status().await.endpoint_id, before.endpoint_id);
    assert_eq!(
        controller
            .status()
            .await
            .transport
            .as_ref()
            .unwrap()
            .tcp_local_address,
        before.transport.as_ref().unwrap().tcp_local_address
    );
    controller.shutdown().await.unwrap();
    let released = tokio::net::TcpListener::bind(
        before
            .transport
            .as_ref()
            .unwrap()
            .tcp_local_address
            .unwrap(),
    )
    .await
    .unwrap();
    drop(released);
    assert!(controller.activate().await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn durable_join_survives_failed_activation_and_replayed_contact_cannot_restore_revoked_peer()
{
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("a");
    let b = root.path().join("b");
    let sa = state(&a).await;
    let sb = state(&b).await;
    let ca = sa.machine_mesh_controller().unwrap();
    let cb = sb.machine_mesh_controller().unwrap();
    let owner = sb.hosts.get_host("local").unwrap().host_id;
    let target = sb
        .sessions
        .create_session(serde_json::from_value(json!({"workspacePath":b,"hostId":owner})).unwrap())
        .await
        .unwrap();
    let token = root.path().join("token");
    private_file(&token, TOKEN.as_bytes());
    let (ua, stop_a, server_a) = server(&sa).await;
    let (ub, stop_b, server_b) = server(&sb).await;
    let invitation = root.path().join("invitation");
    let accepted = root.path().join("accepted");
    let receipt = root.path().join("receipt");
    ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["pairing", "invite", "--out", invitation.to_str().unwrap()],
        )
        .await,
    );
    ok_json(&cli(&ub, &token, root.path(), &["pairing", "activate"]).await);
    let before = cb.status().await;
    let database = b.join("mesh/machine-observations.sqlite3");
    let saved = b.join("mesh/owned-observations-before-failure.sqlite3");
    std::fs::rename(&database, &saved).unwrap();
    std::fs::create_dir(&database).unwrap();
    let partial = cli(
        &ub,
        &token,
        root.path(),
        &[
            "pairing",
            "join",
            "--invitation-file",
            invitation.to_str().unwrap(),
            "--out",
            accepted.to_str().unwrap(),
        ],
    )
    .await;
    assert_eq!(partial.status.code(), Some(1));
    let durable = read_json(&accepted);
    assert!(durable["admission"]["acceptance"].is_object());
    assert!(!durable["activationError"].is_null());
    assert_eq!(durable["runtime"]["state"], "inactive");
    assert_eq!(
        read_json(&b.join("mesh/node-identity.json"))["trustGroupId"],
        read_json(&invitation)["trustGroupId"]
    );
    assert_eq!(cb.status().await.endpoint_id, before.endpoint_id);
    ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &[
                "pairing",
                "publish",
                "--invitation-file",
                invitation.to_str().unwrap(),
                "--acceptance-file",
                accepted.to_str().unwrap(),
                "--out",
                receipt.to_str().unwrap(),
            ],
        )
        .await,
    );
    let remote = format!("peer:{owner}:{}", target.session_id);
    assert!(
        !cli(
            &ua,
            &token,
            root.path(),
            &["session", "get", "--session", &remote]
        )
        .await
        .status
        .success()
    );
    assert!(
        sb.sessions
            .list_history(&target.session_id)
            .await
            .unwrap()
            .is_empty()
    );
    std::fs::rename(
        &database,
        b.join("mesh/owned-observations-blocking-directory"),
    )
    .unwrap();
    std::fs::rename(&saved, &database).unwrap();
    ok_json(&cli(&ub, &token, root.path(), &["pairing", "activate"]).await);
    assert_eq!(cb.status().await.endpoint_id, before.endpoint_id);
    assert_eq!(
        cb.status()
            .await
            .transport
            .as_ref()
            .unwrap()
            .tcp_local_address,
        before.transport.as_ref().unwrap().tcp_local_address
    );
    assert_eq!(
        ok_json(
            &cli(
                &ua,
                &token,
                root.path(),
                &["session", "get", "--session", &remote]
            )
            .await
        )["sessionId"],
        remote
    );
    assert!(
        read_json(&accepted)["admission"]["acceptance"] == durable["admission"]["acceptance"],
        "activation must not issue a second acceptance"
    );
    std::fs::write(a.join("mesh/peers.json"), b"[]").unwrap();
    ok_json(&cli(&ua, &token, root.path(), &["pairing", "activate"]).await);
    let replay_file = root.path().join("replayed-receipt");
    let replay = cli(
        &ua,
        &token,
        root.path(),
        &[
            "pairing",
            "publish",
            "--invitation-file",
            invitation.to_str().unwrap(),
            "--acceptance-file",
            accepted.to_str().unwrap(),
            "--out",
            replay_file.to_str().unwrap(),
        ],
    )
    .await;
    assert_eq!(replay.status.code(), Some(1));
    let replay_result = read_json(&replay_file);
    assert_eq!(replay_result["admission"]["replayed"], true);
    assert!(!replay_result["activationError"].is_null());
    assert_eq!(replay_result["runtime"]["state"], "inactive");
    assert!(
        read_json(&a.join("mesh/peers.json"))
            .as_array()
            .unwrap()
            .is_empty()
    );
    ok_json(&cli(&ua, &token, root.path(), &["pairing", "activate"]).await);
    assert!(
        !cli(
            &ua,
            &token,
            root.path(),
            &["session", "get", "--session", &remote]
        )
        .await
        .status
        .success()
    );
    if let Some(export) = std::env::var_os("PHAROS_PAIRING_EVIDENCE_DIR") {
        let export = PathBuf::from(export);
        std::fs::create_dir_all(&export).unwrap();
        private_file(&export.join("pairing-recovery-proof.json"),&serde_json::to_vec_pretty(&json!({"joinReturnedDurableAcceptance":true,"joinActivationFailed":true,"explicitActivationRecovered":true,"endpointUnchanged":cb.status().await.endpoint_id==before.endpoint_id,"replayedReceipt":true,"revokedDirectoryRemainedEmpty":true,"providerTurns":0,"physicalMachines":1})).unwrap());
    }
    ca.shutdown().await.unwrap();
    cb.shutdown().await.unwrap();
    stop_a.send(()).unwrap();
    stop_b.send(()).unwrap();
    server_a.await.unwrap();
    server_b.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_bonjour_discovery_does_not_enroll_or_select_routes() {
    let initialized = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("off,pharos_lan_probe=debug"))
        .with_ansi(false)
        .without_time()
        .try_init().is_ok();
    eprintln!("fixture_lan_probe_subscriber_initialized={initialized}");
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("a");
    let b = root.path().join("b");
    let sa = state(&a).await;
    let sb = state(&b).await;
    let ca = sa.machine_mesh_controller().unwrap();
    let cb = sb.machine_mesh_controller().unwrap();
    let owner = sb.hosts.get_host("local").unwrap().host_id;
    let token = root.path().join("owner-token");
    private_file(&token, TOKEN.as_bytes());
    let (ua, stop_a, server_a) = server(&sa).await;
    let (ub, stop_b, server_b) = server(&sb).await;
    ok_json(&cli(&ub, &token, root.path(), &["pairing", "activate"]).await);
    let before = ca.status().await;
    assert_eq!(before.state, "unbound");
    assert!(before.endpoint_id.is_none());
    // Emit only static labels and aggregate state if actual discovery fails.
    macro_rules! require_discovered {
        ($observation:expr, $phase:literal) => {{
            let rows = $observation["candidates"].as_array().unwrap();
            let found = rows.iter().find(|c| c["machineId"] == owner);
            if found.is_none() {
                let status = cb.status().await;
                let error = match status.bonjour_error.or_else(|| status.bonjour.as_ref().and_then(|b| b.error)) {
                    None => "none",
                    Some("bonjourSetupUnavailable") => "setup_unavailable",
                    Some("bonjourAdvertisementUnavailable") => "advertisement_unavailable",
                    Some("bonjourNetworkError") => "network_error",
                    Some("bonjourNameConflict") => "name_conflict",
                    Some("bonjourStateUnavailable") => "state_unavailable",
                    Some("bonjourShutdownUnverified") => "shutdown_unverified",
                    Some(_) => "other",
                };
                let advertised = status.bonjour.as_ref().is_some_and(|b| b.advertisement.is_some());
                let announced = status.bonjour.as_ref().is_some_and(|b| b.announcement_observed);
                let family = match status.transport.as_ref().and_then(|t| t.tcp_local_address) {
                    Some(addr) if addr.is_ipv4() => "ipv4",
                    Some(_) => "ipv6",
                    None => "none",
                };
                let complete = $observation["windowComplete"].as_bool();
                panic!("actual B advertisement not discovered: phase={}, error={}, advertised={}, announced={}, window_complete={:?}, candidates={}, listener_family={}", $phase, error, advertised, announced, complete, rows.len(), family);
            }
            found.unwrap()
        }};
    }
    let unsigned = ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["machine", "discover", "--wait-ms", "5000"],
        )
        .await,
    );
    let observed = require_discovered!(unsigned, "unpaired");
    assert_eq!(observed["pairingMatch"], "unpaired");
    assert_eq!(observed["authenticated"], false);
    assert_eq!(observed["reachability"], "unverified");
    assert_eq!(
        observed["port"],
        cb.status()
            .await
            .transport
            .unwrap()
            .tcp_local_address
            .unwrap()
            .port()
    );
    let unsigned_host = observed["addresses"][0].as_str().unwrap().to_owned();
    let unsigned_port = observed["port"].as_u64().unwrap().to_string();
    assert!(
        !cli(
            &ua,
            &token,
            root.path(),
            &[
                "pairing",
                "route",
                "--machine",
                &owner,
                "--transport",
                "tcp",
                "--host",
                &unsigned_host,
                "--port",
                &unsigned_port
            ]
        )
        .await
        .status
        .success()
    );
    assert_eq!(ca.status().await.state, "unbound");
    assert!(ca.status().await.endpoint_id.is_none());
    assert!(!a.join("mesh/peers.json").exists());
    let invitation = root.path().join("invite");
    let joined = root.path().join("join");
    let published = root.path().join("publish");
    ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["pairing", "invite", "--out", invitation.to_str().unwrap()],
        )
        .await,
    );
    ok_json(
        &cli(
            &ub,
            &token,
            root.path(),
            &[
                "pairing",
                "join",
                "--invitation-file",
                invitation.to_str().unwrap(),
                "--out",
                joined.to_str().unwrap(),
            ],
        )
        .await,
    );
    ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &[
                "pairing",
                "publish",
                "--invitation-file",
                invitation.to_str().unwrap(),
                "--acceptance-file",
                joined.to_str().unwrap(),
                "--out",
                published.to_str().unwrap(),
            ],
        )
        .await,
    );
    let peers_before = std::fs::read(a.join("mesh/peers.json")).unwrap();
    let identity_before = std::fs::read(a.join("mesh/node-identity.json")).unwrap();
    let route_before = ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["pairing", "route", "--machine", &owner],
        )
        .await,
    );
    let paired = ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["machine", "discover", "--wait-ms", "3000"],
        )
        .await,
    );
    let observed = require_discovered!(paired, "paired");
    assert_eq!(observed["pairingMatch"], "matchesPairedRecord");
    assert_eq!(observed["authenticated"], false);
    assert_eq!(
        observed["endpointId"],
        cb.status().await.endpoint_id.unwrap()
    );
    assert_eq!(
        std::fs::read(a.join("mesh/peers.json")).unwrap(),
        peers_before
    );
    assert_eq!(
        std::fs::read(a.join("mesh/node-identity.json")).unwrap(),
        identity_before
    );
    assert_eq!(
        ok_json(
            &cli(
                &ua,
                &token,
                root.path(),
                &["pairing", "route", "--machine", &owner]
            )
            .await
        )["route"],
        route_before["route"]
    );
    let discovered_host = observed["addresses"][0].as_str().unwrap().to_owned();
    let discovered_port = observed["port"].as_u64().unwrap().to_string();
    let explicitly_selected = ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &[
                "pairing",
                "route",
                "--machine",
                &owner,
                "--transport",
                "tcp",
                "--host",
                &discovered_host,
                "--port",
                &discovered_port,
            ],
        )
        .await,
    );
    let inventory = ok_json(
        &cli(
            &ua,
            &token,
            root.path(),
            &["machine", "sessions", "--machine", &owner],
        )
        .await,
    );
    assert_eq!(inventory["machineId"], owner);
    let after_explicit_tcp = ca.status().await;
    assert!(
        after_explicit_tcp
            .transport
            .as_ref()
            .unwrap()
            .tcp_outbound_completions
            > 0
    );
    let denied = reqwest::Client::new()
        .post(format!("{ua}/api/v1/machines/discovery"))
        .bearer_auth("unrelated-member")
        .json(&json!({"waitMs":250}))
        .send()
        .await
        .unwrap();
    assert!(denied.status().is_client_error());
    let invalid = reqwest::Client::new()
        .post(format!("{ua}/api/v1/machines/discovery"))
        .bearer_auth(TOKEN)
        .json(&json!({"waitMs":0}))
        .send()
        .await
        .unwrap();
    assert!(invalid.status().is_client_error());
    if let Some(export) = std::env::var_os("PHAROS_PAIRING_EVIDENCE_DIR") {
        let export = PathBuf::from(export);
        std::fs::create_dir_all(&export).unwrap();
        private_file(&export.join("bonjour-product-proof.json"),&serde_json::to_vec_pretty(&json!({"owner":owner,"unpaired":unsigned,"paired":paired,"routeBefore":route_before,"directoryUnchangedDuringDiscovery":true,"identityUnchanged":true,"physicalMachines":1,"provider":"none","noEnrollmentFromDiscovery":true,"explicitlySelectedAfterDiscovery":explicitly_selected,"afterDiscoveredTcpQuery":after_explicit_tcp,"inventoryViaDiscoveredTcp":inventory})).unwrap());
    }
    ca.shutdown().await.unwrap();
    cb.shutdown().await.unwrap();
    stop_a.send(()).unwrap();
    stop_b.send(()).unwrap();
    server_a.await.unwrap();
    server_b.await.unwrap();
}
