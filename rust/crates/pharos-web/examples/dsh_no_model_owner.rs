//! REVIEW CANDIDATE: real managed DSH owner bootstrap; never sends a prompt.
//! The supervising test must own and verify process-tree shutdown separately.
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

type Error = Box<dyn std::error::Error + Send + Sync>;

fn private_dir(path: &Path) -> Result<PathBuf, Error> {
    let meta = std::fs::symlink_metadata(path)?;
    if !path.is_absolute()
        || !meta.is_dir()
        || meta.file_type().is_symlink()
        || meta.permissions().mode() & 0o777 != 0o700
    {
        return Err("private directory required".into());
    }
    Ok(path.canonicalize()?)
}
fn private_token(path: &Path, root: &Path) -> Result<String, Error> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_file()
        || meta.file_type().is_symlink()
        || meta.permissions().mode() & 0o777 != 0o600
        || !path.canonicalize()?.starts_with(root)
    {
        return Err("private token file required".into());
    }
    let token = std::fs::read_to_string(path)?;
    if token.trim().is_empty() {
        return Err("empty token".into());
    }
    Ok(token.trim().to_owned())
}
fn executable_pin(path: &Path, expected: &str) -> Result<(), Error> {
    if !path.is_absolute()
        || !path.is_file()
        || expected.len() != 64
        || !expected
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err("explicit pinned DSH executable required".into());
    }
    // The only argv value is an executable path. Keep and reap this child.
    struct OwnedChild(std::process::Child);
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
            }
            let _ = self.0.wait();
        }
    }
    let mut child = OwnedChild(
        std::process::Command::new("/usr/bin/shasum")
            .arg("-a")
            .arg("256")
            .arg(path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()?,
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.0.try_wait()? {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            return Err("DSH hash deadline".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    use std::io::Read as _;
    let mut stdout = Vec::new();
    child
        .0
        .stdout
        .take()
        .ok_or("DSH hash output unavailable")?
        .take(4096)
        .read_to_end(&mut stdout)?;
    let actual = std::str::from_utf8(&stdout)?
        .split_whitespace()
        .next()
        .unwrap_or("");
    if !status.success() || actual != expected {
        return Err("DSH executable pin mismatch".into());
    }
    Ok(())
}
fn main() -> Result<(), Error> {
    if pharos_agent_session::http_worker::run_guarded_child_if_requested()? {
        return Ok(());
    }
    let mut args = std::env::args_os().skip(1);
    let root = PathBuf::from(args.next().ok_or("private fixture root required")?);
    if args.next().is_some() {
        return Err("unexpected argument".into());
    }
    let root = private_dir(&root)?;
    let node = private_dir(&root.join("node"))?;
    let home = private_dir(&root.join("dsh-home"))?;
    let workspace = private_dir(&root.join("workspace"))?;
    if !node.starts_with(&root)
        || !home.starts_with(&root)
        || !workspace.starts_with(&root)
        || node == home
        || node == workspace
        || home == workspace
    {
        return Err("fixture paths invalid".into());
    }
    let dsh = PathBuf::from(
        std::env::var_os("PHAROS_DSH_EXECUTABLE").ok_or("explicit DSH executable required")?,
    );
    let expected = std::env::var("PHAROS_GATE_DSH_SHA256").map_err(|_| "DSH hash required")?;
    executable_pin(&dsh, &expected)?;
    if std::env::var_os("PHAROS_DSH_HOME")
        .map(PathBuf::from)
        .as_deref()
        != Some(home.as_path())
        || std::env::var_os("PHAROS_DSH_WORKSPACE")
            .map(PathBuf::from)
            .as_deref()
            != Some(workspace.as_path())
    {
        return Err("explicit isolated DSH paths required".into());
    }
    let token = private_token(&root.join("owner-token"), &root)?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run(node, home, workspace, token))
}
async fn run(node: PathBuf, home: PathBuf, workspace: PathBuf, token: String) -> Result<(), Error> {
    // Exact deterministic path used by ManagedHost for this isolated DSH home.
    let provider_state_dir =
        pharos_agent_session::http_worker::runtime_state_dir(&home, "dsh", "default")?;
    let identity = serde_json::from_value(
        json!({"deviceId":"synthetic-owner","displayName":"Synthetic fixture","trustGroupId":"fixture","membershipEpoch":1,"signingPublicKeyB64":"fixture","roles":["host"]}),
    )?;
    // Complete fallible socket/auth setup before allocating Node workers.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let owner_auth =
        pharos_web::AuthToken::new(token.clone()).map_err(|_| "invalid owner token")?;
    let state = pharos_http::build_node_state(pharos_http::NodeOptions {
        data_dir: node,
        identity,
        session_adapter: pharos_http::SessionAdapterChoice::Dsh,
    })
    .map_err(|_| "real DSH Node unavailable")?;
    // The DSH adapter constructor does not start the provider; start() either
    // returns ownership of all spawned tasks or fails before spawning them.
    let mut runtime = pharos_http::NodeRuntime::start(&state)?;
    let app =
        pharos_web::auth::with_node_owner_auth(pharos_http::node_router(state.clone()), owner_auth);
    let (stop, wait) = tokio::sync::oneshot::channel::<()>();
    let mut server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = wait.await;
            })
            .await
    });
    let phase = async {
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(30)).build().map_err(|_| "client unavailable")?;
        let denied = client.get(format!("{base}/api/v1/sessions")).send().await.map_err(|_| "auth probe failed")?;
        if denied.status() != reqwest::StatusCode::UNAUTHORIZED { return Err("owner auth not enforced"); }
        let created = client.post(format!("{base}/api/v1/sessions")).bearer_auth(&token)
            .json(&json!({"workspacePath":workspace,"permissionPreset":"workspace-write"}))
            .send().await.map_err(|_| "session create request failed")?;
        if !created.status().is_success() { return Err("real DSH session create failed"); }
        let created: Value = created.json().await.map_err(|_| "session response invalid")?;
        let session = created["sessionId"].as_str().filter(|id|!id.is_empty() && id.bytes().all(|b|b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).ok_or("session ID invalid")?;
        let history = client.get(format!("{base}/api/v1/sessions/{session}/history")).bearer_auth(&token).send().await.map_err(|_| "history request failed")?;
        if !history.status().is_success() { return Err("real session history unavailable"); }
        let history: Value = history.json().await.map_err(|_| "history response invalid")?;
        let count = history.as_array().ok_or("history response invalid")?.len();
        // Deliberately no POST to the messages endpoint in this phase.
        Ok::<_, &'static str>(json!({"phase":"session_created","auth_rejected":true,"history_count":count,"model_messages_sent":0}))
    }.await;
    let _ = stop.send(());
    let server_joined = matches!(
        tokio::time::timeout(Duration::from_secs(10), &mut server).await,
        Ok(Ok(Ok(())))
    );
    if !server_joined {
        server.abort();
        let _ = server.await;
    }
    // A timeout drops only this borrowed future, not the runtime or its task
    // handles. Retry on the same runtime before attempting provider shutdown.
    let mut producers_future_completed = false;
    for _ in 0..2 {
        if tokio::time::timeout(Duration::from_secs(10), runtime.stop_producers())
            .await
            .is_ok()
        {
            producers_future_completed = true;
            break;
        }
    }
    // Completion means every producer JoinHandle was awaited, but this API
    // logs and discards JoinError, so individual success remains unknown.
    // Keep NodeState and its borrower alive for the weak instance lookup.
    let provider_handle = if producers_future_completed {
        pharos_agent_session::http_worker::OwnedInstanceHandle::for_state_dir(&provider_state_dir)
    } else {
        Err(pharos_agent_session::http_worker::OwnedShutdownError::Busy)
    };
    let provider_shutdown = match provider_handle {
        Ok(handle) => tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            loop {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return Err("provider shutdown deadline");
                }
                match handle.shutdown_owned(remaining) {
                    Ok(report) => return Ok(report),
                    Err(
                        pharos_agent_session::http_worker::OwnedShutdownError::Timeout
                        | pharos_agent_session::http_worker::OwnedShutdownError::Control
                        | pharos_agent_session::http_worker::OwnedShutdownError::BadAck,
                    ) => {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => return Err("provider ownership or worker error"),
                }
            }
        })
        .await
        .unwrap_or(Err("provider shutdown task failed")),
        Err(_) => Err("process-owned DSH handle unavailable"),
    };
    let runtime_future_completed = tokio::time::timeout(Duration::from_secs(20), runtime.finish())
        .await
        .is_ok();
    drop(state);
    let phase_succeeded = phase.is_ok();
    let provider_group_reaped = provider_shutdown.as_ref().ok().and_then(|report| {
        if report.supervisor_finished {
            report.provider_group_reaped
        } else {
            None
        }
    });
    let provider_final_gone = producers_future_completed && provider_group_reaped == Some(true);
    let control_acknowledged = provider_shutdown
        .as_ref()
        .ok()
        .map(|report| report.control_acknowledged);
    println!(
        "{}",
        json!({"phase":if phase.is_ok() {"completed"} else {"failed"},"server_joined":server_joined,"producers_future_completed":producers_future_completed,"producer_task_results":"unavailable","runtime_future_completed":runtime_future_completed,"runtime_task_results":"unavailable","provider_group_reaped":provider_group_reaped,"provider_final_gone":provider_final_gone,"control_acknowledged":control_acknowledged,"result":phase.ok()})
    );
    if !phase_succeeded
        || !server_joined
        || !producers_future_completed
        || !runtime_future_completed
        || !provider_final_gone
    {
        return Err("fixture shutdown incomplete".into());
    }
    Ok(())
}
