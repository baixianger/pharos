//! Background device sign-in for the TUI. Only display-safe events cross into the UI.
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};
use url::Url;

pub(crate) enum AuthCommand {
    Cancel,
    SelectWorkspace(String),
    AcceptReady,
}
pub(crate) enum AuthEvent {
    Notice { uri: String, user_code: String },
    Workspaces(Vec<String>),
    Ready { tenant: String },
    Accepted { tenant: String, lock: Arc<fs::File> },
    Failed(String),
}
pub(crate) struct AuthHandle {
    pub events: Receiver<AuthEvent>,
    pub commands: SyncSender<AuthCommand>,
    cancelled: Arc<Mutex<bool>>,
    worker: Option<thread::JoinHandle<Result<(), String>>>,
    #[cfg(test)]
    ready_queued: Arc<std::sync::atomic::AtomicBool>,
}
impl AuthHandle {
    pub fn shutdown(&mut self) -> Result<(), String> {
        self.cancel();
        match self.worker.take() {
            Some(worker) => worker
                .join()
                .map_err(|_| "Authentication worker stopped unexpectedly".to_string())?,
            None => Ok(()),
        }
    }
    pub fn cancel(&self) {
        if let Ok(mut c) = self.cancelled.lock() {
            *c = true;
        }
        let _ = self.commands.try_send(AuthCommand::Cancel);
    }
}
impl Drop for AuthHandle {
    fn drop(&mut self) {
        if let Err(error) = self.shutdown() {
            eprintln!("pharos tui: {error}");
        }
    }
}
fn emit(tx: &SyncSender<AuthEvent>, event: AuthEvent) -> Result<(), String> {
    tx.try_send(event).map_err(|e| {
        match e {
            TrySendError::Full(_) => "Authentication UI is busy",
            TrySendError::Disconnected(_) => "Authentication UI closed",
        }
        .into()
    })
}
fn is_cancelled(c: &Mutex<bool>) -> bool {
    c.lock().map(|v| *v).unwrap_or(true)
}

fn preferred_workspace(
    list: &[String],
    preferred: Option<String>,
) -> Result<Option<String>, String> {
    if let Some(id) = preferred {
        return if list.contains(&id) {
            Ok(Some(id))
        } else {
            Err("Selected workspace is not accessible".into())
        };
    }
    Ok(if list.len() == 1 {
        Some(list[0].clone())
    } else {
        None
    })
}

/// The lock is acquired before starting the worker and passed to the caller on Accepted.
pub(crate) fn start(
    base: Url,
    origin: Url,
    file: PathBuf,
    state_dir: PathBuf,
    preferred: Option<String>,
) -> Result<AuthHandle, String> {
    if !file.is_absolute() {
        return Err("Session path must be absolute".into());
    }
    pharos_platform::create_private_dir(&state_dir)
        .map_err(|_| "Cannot create private TUI state directory")?;
    let path = state_dir.join("lock");
    let lock = match pharos_platform::create_private_file(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            pharos_platform::open_private_file(&path).map_err(|_| "Cannot open TUI lock")?
        }
        Err(_) => return Err("Cannot create TUI lock".into()),
    };
    lock.try_lock()
        .map_err(|_| "Another Pharos TUI is using this login")?;
    let lock = Arc::new(lock);
    let (events_tx, events) = mpsc::sync_channel(4);
    let (commands, commands_rx) = mpsc::sync_channel(4);
    let cancelled = Arc::new(Mutex::new(false));
    let flag = Arc::clone(&cancelled);
    #[cfg(test)]
    let ready_queued = Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(test)]
    let ready_marker = Arc::clone(&ready_queued);
    let worker = thread::spawn(move || {
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(Duration::from_secs(8))
            .build();
        let stage = file
            .parent()
            .expect("absolute path has parent")
            .join(format!(
                ".pharos-pending-{}-{:?}",
                std::process::id(),
                thread::current().id()
            ));
        let mut created = false;
        let mut committed = false;
        let mut owned_session: Option<String> = None;
        let mut session_path = file.clone();
        let result = (|| -> Result<(), String> {
            match fs::symlink_metadata(&file) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    crate::tenant_commands::device_login_controlled(
                        &agent,
                        &base,
                        &origin,
                        &stage,
                        |uri, user| {
                            if emit(
                                &events_tx,
                                AuthEvent::Notice {
                                    uri: uri.into(),
                                    user_code: user.into(),
                                },
                            )
                            .is_err()
                            {
                                if let Ok(mut c) = flag.lock() {
                                    *c = true;
                                }
                            }
                        },
                        &flag,
                    )?;
                    created = true;
                    session_path = stage.clone();
                    owned_session = Some(crate::tenant_commands::read_session(
                        &stage, &base, &origin,
                    )?);
                }
                Err(_) => return Err("Cannot inspect user session".into()),
            }
            if is_cancelled(&flag) {
                return Err("Authentication cancelled".into());
            }
            let session = crate::tenant_commands::read_session(&session_path, &base, &origin)?;
            let me: Value = crate::tenant_commands::request(
                &agent,
                "GET",
                crate::tenant_commands::endpoint(&base, &["api", "v1", "me"])?,
                &origin,
                Some(&session),
                None,
                None,
            )?
            .into_json()
            .map_err(|_| "Invalid identity response")?;
            if is_cancelled(&flag) {
                return Err("Authentication cancelled".into());
            }
            if me["id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
                .is_none()
            {
                return Err("Invalid identity response".into());
            }
            let value: Value = crate::tenant_commands::request(
                &agent,
                "GET",
                crate::tenant_commands::endpoint(&base, &["api", "v1", "tenants"])?,
                &origin,
                Some(&session),
                None,
                None,
            )?
            .into_json()
            .map_err(|_| "Invalid workspace list")?;
            if is_cancelled(&flag) {
                return Err("Authentication cancelled".into());
            }
            let list: Vec<String> = value["tenants"]
                .as_array()
                .ok_or("Invalid workspace list")?
                .iter()
                .map(|v| {
                    v["tenantId"]
                        .as_str()
                        .filter(|s| {
                            !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
                        })
                        .map(str::to_owned)
                        .ok_or("Invalid workspace list")
                })
                .collect::<Result<_, _>>()?;
            if list.is_empty() {
                return Err("No accessible workspace".into());
            }
            let tenant = if let Some(id) = preferred_workspace(&list, preferred)? {
                id
            } else {
                emit(&events_tx, AuthEvent::Workspaces(list.clone()))?;
                loop {
                    if is_cancelled(&flag) {
                        return Err("Authentication cancelled".into());
                    }
                    match commands_rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(AuthCommand::SelectWorkspace(id)) if list.contains(&id) => break id,
                        Ok(AuthCommand::Cancel) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                            return Err("Authentication cancelled".into());
                        }
                        _ => {}
                    }
                }
            };
            emit(
                &events_tx,
                AuthEvent::Ready {
                    tenant: tenant.clone(),
                },
            )?;
            #[cfg(test)]
            ready_marker.store(true, std::sync::atomic::Ordering::Release);
            loop {
                if is_cancelled(&flag) {
                    return Err("Authentication cancelled".into());
                }
                match commands_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(AuthCommand::AcceptReady) => break,
                    Ok(AuthCommand::Cancel) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err("Authentication cancelled".into());
                    }
                    _ => {}
                }
            }
            let guard = flag.lock().map_err(|_| "Authentication cancelled")?;
            if *guard {
                return Err("Authentication cancelled".into());
            }
            if created {
                fs::hard_link(&stage, &file).map_err(|_| "Cannot publish user session")?;
                committed = true;
                fs::remove_file(&stage).map_err(
                    |_| "Session published; remove the remaining private staging link before use",
                )?;
                crate::tenant_commands::sync_directory(
                    file.parent().ok_or("Invalid session path")?,
                )
                .map_err(|_| "Session published; directory sync failed")?;
            }
            // AcceptReady is the commit point. A closed UI never undoes a committed login.
            let _ = emit(
                &events_tx,
                AuthEvent::Accepted {
                    tenant,
                    lock: Arc::clone(&lock),
                },
            );
            Ok(())
        })();
        let mut cleanup_failed = false;
        let mut finalization_failed = false;
        if let Err(error) = result {
            if committed {
                finalization_failed = true;
            }
            if created && !committed {
                if let Err(e) = fs::remove_file(&stage) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        cleanup_failed = true;
                    }
                }
                if let Some(session) = owned_session.as_deref() {
                    if crate::tenant_commands::request(
                        &agent,
                        "POST",
                        crate::tenant_commands::endpoint(&base, &["auth", "sign-out"]).unwrap(),
                        &origin,
                        Some(session),
                        Some(serde_json::json!({})),
                        None,
                    )
                    .is_err()
                    {
                        cleanup_failed = true;
                    }
                } else {
                    cleanup_failed = true;
                }
            }
            if error == crate::tenant_commands::AUTH_CLEANUP_FAILED {
                cleanup_failed = true;
            }
            let message = if cleanup_failed {
                crate::tenant_commands::AUTH_CLEANUP_FAILED.to_string()
            } else if finalization_failed {
                "Login saved; local finalization failed".to_string()
            } else {
                error
            };
            let _ = emit(&events_tx, AuthEvent::Failed(message));
        }
        if cleanup_failed {
            Err(crate::tenant_commands::AUTH_CLEANUP_FAILED.into())
        } else if finalization_failed {
            Err("Login saved; local finalization failed".into())
        } else {
            Ok(())
        }
    });
    Ok(AuthHandle {
        events,
        commands,
        cancelled,
        worker: Some(worker),
        #[cfg(test)]
        ready_queued,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn unaccepted_ready_drop_revokes_only_new_session() {
        exercise(false, false, true, false, false);
    }
    #[cfg(unix)]
    #[test]
    fn accept_commits_login_even_if_ui_closes() {
        exercise(false, true, true, false, false);
    }
    #[cfg(unix)]
    #[test]
    fn unaccepted_ready_drop_preserves_existing_session() {
        exercise(true, false, true, false, false);
    }

    #[cfg(unix)]
    #[test]
    fn ready_queued_but_never_read_drop_revokes_new_session() {
        exercise(false, false, false, false, false);
    }

    #[cfg(unix)]
    #[test]
    fn real_process_exit_waits_for_revocation() {
        exercise(false, false, true, true, false);
    }

    #[cfg(unix)]
    #[test]
    fn revocation_failure_is_reported() {
        exercise(false, false, true, false, true);
    }

    #[cfg(unix)]
    #[test]
    #[ignore]
    fn subprocess_exit_fixture() {
        let base = Url::parse(&std::env::var("PHAROS_TEST_BASE").unwrap()).unwrap();
        let root = PathBuf::from(std::env::var_os("PHAROS_TEST_ROOT").unwrap());
        let handle = start(
            base.clone(),
            base,
            root.join("session"),
            root.join("state"),
            None,
        )
        .unwrap();
        loop {
            match handle.events.recv_timeout(Duration::from_secs(8)).unwrap() {
                AuthEvent::Ready { .. } => break,
                AuthEvent::Notice { .. } => (),
                _ => panic!("unexpected auth event"),
            }
        }
        // Returning drops the handle, then this test process exits.
    }

    #[cfg(unix)]
    fn exercise(existing: bool, accept: bool, consume_ready: bool, subprocess: bool, revoke_failure: bool) {
        use std::{
            io::{Read, Write},
            os::unix::fs::PermissionsExt,
            sync::atomic::{AtomicBool, Ordering},
            time::Instant,
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let server_base = base.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let revoked = Arc::new(AtomicBool::new(false));
        let rev = revoked.clone();
        let release = Arc::new(AtomicBool::new(!subprocess));
        let server_release = release.clone();
        let peer = thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut raw = Vec::new();
                let mut buf = [0; 2048];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let h = String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase();
                        let len = h
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length: ")
                                    .and_then(|v| v.parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if raw.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }
                let request = String::from_utf8_lossy(&raw);
                let first = request.lines().next().unwrap();
                let body = if first.contains("/auth/device/code") {serde_json::json!({"device_code":"private", "user_code":"ABCD", "verification_uri":format!("{server_base}device"), "expires_in":60, "interval":1})} else if first.contains("/auth/device/token") {serde_json::json!({"access_token":"synthetic-user-token"})} else if first.contains("/api/v1/me") {serde_json::json!({"id":"person"})} else if first.contains("/api/v1/tenants") {serde_json::json!({"tenants":[{"tenantId":"one"}]})} else if first.contains("/auth/sign-out") {rev.store(true,Ordering::SeqCst); while !server_release.load(Ordering::SeqCst) { thread::sleep(Duration::from_millis(5)); } serde_json::json!({"ok":true})} else {panic!("unexpected path")}.to_string();
                let status = if revoke_failure && first.contains("/auth/sign-out") { "500 Internal Server Error" } else { "200 OK" };
                write!(stream,"HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",status,body.len(),body).unwrap();
            }
        });
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("session");
        let state = tmp.path().join("state");
        let url = Url::parse(&base).unwrap();
        if existing {
            fs::write(&file,serde_json::json!({"version":1,"authKind":"userBearer","base":url.as_str(),"origin":url.as_str(),"accessToken":"existing-synthetic"}).to_string()).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        }
        if subprocess {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tui_cloud_auth::tests::subprocess_exit_fixture",
                    "--ignored",
                ])
                .env("PHAROS_TEST_BASE", &base)
                .env("PHAROS_TEST_ROOT", tmp.path())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !revoked.load(Ordering::SeqCst) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            let reached = revoked.load(Ordering::SeqCst);
            let still_running = child.try_wait().unwrap().is_none();
            release.store(true, Ordering::SeqCst);
            let status = child.wait().unwrap();
            stop.store(true, Ordering::SeqCst);
            peer.join().unwrap();
            assert!(reached, "child did not attempt revocation");
            assert!(still_running, "child exited before revocation completed");
            assert!(status.success(), "child failed");
            assert!(!file.exists());
            assert!(!fs::read_dir(tmp.path()).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".pharos-pending-")
            }));
            return;
        }
        let mut handle = start(url.clone(), url.clone(), file.clone(), state.clone(), None).unwrap();
        if consume_ready {
            loop {
                match handle.events.recv_timeout(Duration::from_secs(4)).unwrap() {
                    AuthEvent::Ready { .. } => break,
                    AuthEvent::Notice { .. } => {}
                    _ => panic!("unexpected auth event"),
                }
            }
        } else {
            let deadline = Instant::now() + Duration::from_secs(4);
            while !handle.ready_queued.load(Ordering::Acquire) {
                if Instant::now() >= deadline {
                    let stages: Vec<&str> = handle
                        .events
                        .try_iter()
                        .map(|event| match event {
                            AuthEvent::Notice { .. } => "notice",
                            AuthEvent::Workspaces(_) => "workspaces",
                            AuthEvent::Ready { .. } => "ready",
                            AuthEvent::Accepted { .. } => "accepted",
                            AuthEvent::Failed(_) => "failed",
                        })
                        .collect();
                    panic!("Ready was not queued; observed event stages: {stages:?}");
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
        if accept {
            handle.commands.send(AuthCommand::AcceptReady).unwrap();
            match handle.events.recv_timeout(Duration::from_secs(4)).unwrap() {
                AuthEvent::Accepted { .. } => {}
                _ => panic!("missing acceptance"),
            };
        }
        let shutdown = handle.shutdown();
        if revoke_failure { assert_eq!(shutdown.unwrap_err(), crate::tenant_commands::AUTH_CLEANUP_FAILED); } else { shutdown.unwrap(); }
        drop(handle);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let lock = pharos_platform::open_private_file(&state.join("lock")).unwrap();
            if lock.try_lock().is_ok() {
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(file.exists(), existing || accept);
        assert_eq!(revoked.load(Ordering::SeqCst), !existing && !accept);
        stop.store(true, Ordering::SeqCst);
        peer.join().unwrap();
    }

    #[test]
    fn explicit_unknown_workspace_is_rejected_without_fallback() {
        let list = vec!["one".to_owned()];
        assert!(preferred_workspace(&list, Some("other".into())).is_err());
        assert_eq!(
            preferred_workspace(&list, None).unwrap(),
            Some("one".into())
        );
        assert_eq!(
            preferred_workspace(&["one".into(), "two".into()], None).unwrap(),
            None
        );
    }

    #[test]
    fn competing_worker_cannot_take_existing_scope_lock() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        pharos_platform::create_private_dir(&state).unwrap();
        let held = pharos_platform::create_private_file(&state.join("lock")).unwrap();
        held.try_lock().unwrap();
        let base = Url::parse("http://127.0.0.1:12345/").unwrap();
        let result = start(base.clone(), base, root.path().join("session"), state, None);
        assert!(result.err().unwrap().contains("Another Pharos TUI"));
        assert!(!root.path().join("session").exists());
    }
}
