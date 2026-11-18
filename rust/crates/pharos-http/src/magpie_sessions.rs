//! Pinned Magpie metadata mapping. No native format or credential parsers.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use pharos_session::{DiscoveredSessionRecord, LifecycleStore};
use serde::Deserialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::machine_discovery::{DiscoveryScanResult, coalesce_discovered_records};

pub const MAGPIE_REVISION: &str = "88b65d7584a542222dd6314298a467375c6823af";
pub const PROVIDERS: &[&str] = &["claude", "codex", "dsh", "cursor-acp", "agy", "opencode"];
const AGENTS: &[&str] = &[
    "claude",
    "codex",
    "dsh",
    "cursor",
    "agy",
    "antigravity",
    "opencode",
];
const MAX_PAYLOAD: u64 = 16 * 1024 * 1024;

/// One on-demand process at a time. Its exec-based bootstrap keeps the owned
/// process handle valid across portable-profile initialization and collection.
#[derive(Debug)]
pub struct MagpieSessionReader {
    executable: PathBuf,
    profile: PathBuf,
    gate: Mutex<()>,
}

impl MagpieSessionReader {
    pub(crate) fn executable(&self) -> &Path {
        &self.executable
    }

    pub fn new(executable: PathBuf, profile: PathBuf) -> Result<Self, &'static str> {
        if !executable.is_absolute() || !executable.is_file() || !profile.is_absolute() {
            return Err("magpie_session_reader_requires_absolute_paths");
        }
        Ok(Self {
            executable,
            profile,
            gate: Mutex::new(()),
        })
    }

    pub(crate) fn from_env(profile: PathBuf) -> Result<Option<Self>, &'static str> {
        let explicit = std::env::var_os("PHAROS_MAGPIE_READER");
        let executable = match explicit {
            Some(path) => PathBuf::from(path),
            None => {
                let exe =
                    std::env::current_exe().map_err(|_| "magpie_reader_location_unavailable")?;
                let sibling = exe
                    .parent()
                    .ok_or("magpie_reader_location_unavailable")?
                    .join("pharos-magpie-reader");
                if !sibling.exists() {
                    return Ok(None);
                }
                sibling
            }
        };
        let profile = if profile.is_absolute() {
            profile
        } else {
            std::env::current_dir()
                .map_err(|_| "magpie_reader_profile_unavailable")?
                .join(profile)
        };
        Self::new(executable, profile).map(Some)
    }

    pub fn scan(&self, store: &LifecycleStore) -> DiscoveryScanResult {
        let Ok(_guard) = self.gate.try_lock() else {
            return unavailable_scan(store, "magpie_session_reader_busy");
        };
        match read_process(&self.executable, &self.profile, Duration::from_secs(30))
            .and_then(|bytes| parse_scan(&bytes, store))
        {
            Ok(scan) => scan,
            Err(reason) => unavailable_scan(store, reason),
        }
    }
}

fn read_process(
    executable: &Path,
    profile: &Path,
    timeout: Duration,
) -> Result<Vec<u8>, &'static str> {
    let mut command = Command::new(executable);
    command
        .arg("--profile")
        .arg(profile)
        .env("MAGPIE_NO_ACCOUNTS", "1");
    read_helper(command, b"{\"payloadVersion\":1,\"limit\":2000}", timeout)
}

/// Owned private helper process, including its native CLI descendants. On Unix
/// the leader is observed without reaping before its process group is ended;
/// its reserved PID therefore cannot be reused by an unrelated process.
pub(crate) fn read_helper(
    mut command: Command,
    request: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, &'static str> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "magpie_session_reader_start_failed")?;
    let input = child
        .stdin
        .take()
        .ok_or("magpie_session_reader_pipe_failed")?;
    if {
        let mut input = input;
        input.write_all(request)
    }
    .is_err()
    {
        kill_owned_helper(&mut child);
        let _ = child.wait();
        return Err("magpie_session_reader_input_failed");
    }
    let output = child
        .stdout
        .take()
        .ok_or("magpie_session_reader_pipe_failed")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        output
            .take(MAX_PAYLOAD + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let started = Instant::now();
    let terminal = loop {
        match helper_exited(&mut child) {
            Ok(true) => {
                kill_owned_helper(&mut child);
                break child
                    .wait()
                    .map_err(|_| "magpie_session_reader_wait_failed");
            }
            Err(_) => {
                kill_owned_helper(&mut child);
                let _ = child.wait();
                break Err("magpie_session_reader_wait_failed");
            }
            Ok(false) if started.elapsed() >= timeout => {
                kill_owned_helper(&mut child);
                let _ = child.wait();
                break Err("magpie_session_reader_timed_out");
            }
            Ok(false) => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let bytes = reader
        .join()
        .map_err(|_| "magpie_session_reader_output_failed")?
        .map_err(|_| "magpie_session_reader_output_failed")?;
    if bytes.len() as u64 > MAX_PAYLOAD {
        return Err("magpie_session_reader_payload_too_large");
    }
    if !terminal?.success() {
        return Err("magpie_session_reader_failed");
    }
    Ok(bytes)
}

#[cfg(unix)]
fn helper_exited(child: &mut std::process::Child) -> std::io::Result<bool> {
    // SAFETY: initialized OS siginfo storage, a PID from our unreaped Child,
    // and WNOWAIT preserve ownership until kill_owned_helper + Child::wait.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            child.id(),
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(info.si_signo != 0)
}

#[cfg(not(unix))]
fn helper_exited(child: &mut std::process::Child) -> std::io::Result<bool> {
    child.try_wait().map(|status| status.is_some())
}

fn kill_owned_helper(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        // SAFETY: process_group(0) created this group for this unreaped child.
        // It contains only the helper and descendants of that owned request.
        unsafe {
            libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Listing {
    payload_version: u32,
    upstream_revision: String,
    sampled_at: String,
    agents: Vec<String>,
    source_completeness: String,
    reason: String,
    truncated: bool,
    sessions: Vec<Row>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Row {
    agent: String,
    native_id: String,
    workspace_path: String,
    title: String,
    updated_at: Option<String>,
    resume_command: Option<String>,
    read_only: bool,
    source_path: String,
    tokens_used: Option<u64>,
}

fn provider(agent: &str) -> Option<&str> {
    match agent {
        "cursor" => Some("cursor-acp"),
        "antigravity" => Some("agy"),
        other if AGENTS.contains(&other) => Some(other),
        _ => None,
    }
}

fn timestamp(value: &str) -> Option<OffsetDateTime> {
    let parsed = OffsetDateTime::parse(value, &Rfc3339).ok()?;
    (parsed.unix_timestamp() > 0
        && parsed <= OffsetDateTime::now_utc() + time::Duration::seconds(5))
    .then_some(parsed)
}

/// A failed/partial library scan can retain observations but cannot certify
/// deletion or completeness. Existing tombstones still have final authority.
pub fn parse_scan(
    payload: &[u8],
    store: &LifecycleStore,
) -> Result<DiscoveryScanResult, &'static str> {
    let input: Listing =
        serde_json::from_slice(payload).map_err(|_| "invalid_magpie_session_payload")?;
    if input.payload_version != 1
        || input.upstream_revision != MAGPIE_REVISION
        || input.source_completeness != "unknown"
        || input.reason != "upstream_listing_does_not_report_provider_health"
        || timestamp(&input.sampled_at).is_none()
        || input.sessions.len() > 2000
        || input.agents.len() != AGENTS.len()
        || input
            .agents
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>()
            != AGENTS.iter().copied().collect()
    {
        return Err("invalid_magpie_session_contract");
    }
    let mut result = DiscoveryScanResult {
        stale_providers: PROVIDERS.iter().map(|s| s.to_string()).collect(),
        observation: Some(pharos_api::MachineObservation {
            status: "partial".into(),
            source: "magpie_session_library".into(),
            sampled_at: Some(input.sampled_at),
            reason: Some(
                if input.truncated {
                    "magpie_session_limit_reached"
                } else {
                    "upstream_listing_does_not_report_provider_health"
                }
                .into(),
            ),
        }),
        ..Default::default()
    };
    for row in input.sessions {
        let agent = provider(&row.agent).ok_or("unsupported_magpie_session_provider")?;
        let date = row
            .updated_at
            .as_deref()
            .and_then(timestamp)
            .ok_or("invalid_magpie_session_timestamp")?;
        if row.native_id.trim().is_empty()
            || row.native_id.len() > 512
            || row.native_id.chars().any(char::is_control)
            || row.source_path.is_empty()
            || row.source_path.len() > 8192
            || row.source_path.contains('\0')
            || row.workspace_path.len() > 8192
            || row.tokens_used.is_some_and(|n| n > i64::MAX as u64)
            || row
                .resume_command
                .as_ref()
                .is_some_and(|s| s.len() > 8192 || s.contains('\0'))
        {
            return Err("invalid_magpie_session_metadata");
        }
        let synthetic = format!("discovered:{agent}:local:{}", row.native_id);
        if store
            .is_deleted(&row.native_id)
            .map_err(|_| "discovery_cache_unreadable")?
            || store
                .is_deleted(&synthetic)
                .map_err(|_| "discovery_cache_unreadable")?
        {
            continue;
        }
        result.records.push(DiscoveredSessionRecord {
            agent: agent.into(),
            machine_id: "local".into(),
            native_id: row.native_id,
            cwd: row.workspace_path,
            title: row.title.chars().take(96).collect(),
            model: None,
            updated_at: date
                .format(&Rfc3339)
                .map_err(|_| "invalid_magpie_session_timestamp")?,
            source_path: row.source_path,
            size: 0,
            mtime: date.unix_timestamp(),
            parse_offset: 0,
            tokens_used: row.tokens_used.unwrap_or(0),
            resume_command: if row.read_only {
                None
            } else {
                row.resume_command
            },
            resume_command_known: true,
        });
    }
    result.records = coalesce_discovered_records(result.records);
    let keys: HashSet<_> = result
        .records
        .iter()
        .map(|r| (r.agent.clone(), r.native_id.clone()))
        .collect();
    let cached = store
        .list_discovered_sessions(Some("local"))
        .map_err(|_| "discovery_cache_unreadable")?;
    for record in &result.records {
        store
            .upsert_discovered_session(record)
            .map_err(|_| "discovery_cache_write_failed")?;
    }
    result.records.extend(
        cached
            .into_iter()
            .filter(|r| !keys.contains(&(r.agent.clone(), r.native_id.clone()))),
    );
    result.stale_providers.sort();
    result.records.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.native_id.cmp(&b.native_id))
    });
    Ok(result)
}

pub(crate) fn unavailable_scan(
    store: &LifecycleStore,
    reason: &'static str,
) -> DiscoveryScanResult {
    DiscoveryScanResult {
        records: store
            .list_discovered_sessions(Some("local"))
            .unwrap_or_default(),
        stale_providers: PROVIDERS.iter().map(|s| s.to_string()).collect(),
        observation: Some(pharos_api::MachineObservation {
            status: "unavailable".into(),
            source: "magpie_session_library".into(),
            sampled_at: None,
            reason: Some(reason.into()),
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_discovery::merge_machine_sessions;
    use serde_json::json;

    #[cfg(unix)]
    fn executable(root: &Path, code: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = root.join("owned-reader.py");
        std::fs::write(&path, format!("#!/usr/bin/env python3\n{code}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn payload() -> serde_json::Value {
        json!({"payloadVersion":1,"upstreamRevision":MAGPIE_REVISION,"sampledAt":OffsetDateTime::now_utc().format(&Rfc3339).unwrap(),"agents":AGENTS,"sourceCompleteness":"unknown","reason":"upstream_listing_does_not_report_provider_health","truncated":false,"sessions":[{"agent":"cursor","nativeId":"editor-history","workspacePath":"/repo","title":"Editor","updatedAt":"2026-11-18T12:00:00Z","resumeCommand":null,"readOnly":true,"sourcePath":"/native/state.vscdb","tokensUsed":7}]})
    }

    #[test]
    fn read_only_native_history_never_gets_a_fabricated_resume_command() {
        let store = LifecycleStore::open_in_memory().unwrap();
        let scan = parse_scan(&serde_json::to_vec(&payload()).unwrap(), &store).unwrap();
        let response = merge_machine_sessions("owner", vec![], scan);
        assert_eq!(response.sessions.len(), 1);
        assert_eq!(
            response.sessions[0].resume_command, None,
            "a Cursor editor history cannot resume through agent CLI"
        );
    }

    #[test]
    fn incomplete_or_truncated_inventory_retains_cache_but_tombstones_win() {
        let store = LifecycleStore::open_in_memory().unwrap();
        let mut input = payload();
        parse_scan(&serde_json::to_vec(&input).unwrap(), &store).unwrap();
        input["sessions"] = json!([]);
        input["truncated"] = json!(true);
        let scan = parse_scan(&serde_json::to_vec(&input).unwrap(), &store).unwrap();
        assert_eq!(scan.records.len(), 1);
        assert_eq!(
            scan.observation.unwrap().reason.as_deref(),
            Some("magpie_session_limit_reached")
        );
        store
            .mark_deleted(
                "discovered:cursor-acp:local:editor-history",
                "local",
                "cursor-acp",
                None,
                None,
                None,
            )
            .unwrap();
        assert!(
            parse_scan(&serde_json::to_vec(&payload()).unwrap(), &store)
                .unwrap()
                .records
                .is_empty()
        );
        assert!(unavailable_scan(&store, "reader_failed").records.is_empty());
    }

    #[test]
    fn invalid_owner_contract_never_changes_existing_metadata() {
        let store = LifecycleStore::open_in_memory().unwrap();
        parse_scan(&serde_json::to_vec(&payload()).unwrap(), &store).unwrap();
        for field in ["upstreamRevision", "sourceCompleteness", "sampledAt"] {
            let mut input = payload();
            input[field] = json!("invalid");
            assert!(parse_scan(&serde_json::to_vec(&input).unwrap(), &store).is_err());
        }
        let cached = store.list_discovered_sessions(Some("local")).unwrap();
        assert_eq!(cached.len(), 1);
        assert!(cached[0].resume_command_known);
        assert!(cached[0].resume_command.is_none());
    }

    #[test]
    fn retained_inventory_cannot_overflow_the_shared_machine_wire_limit() {
        let store = LifecycleStore::open_in_memory().unwrap();
        let template = parse_scan(&serde_json::to_vec(&payload()).unwrap(), &store)
            .unwrap()
            .records
            .remove(0);
        let mut scan = DiscoveryScanResult::default();
        for n in 0..=pharos_protocol::host_session::MAX_LISTED_SESSIONS {
            let mut record = template.clone();
            record.native_id = format!("native-{n:04}");
            scan.records.push(record);
        }
        let response = merge_machine_sessions("owner", vec![], scan);
        assert_eq!(
            response.sessions.len(),
            pharos_protocol::host_session::MAX_LISTED_SESSIONS
        );
        assert!(response.inventory_stale);
        assert_eq!(
            response.observation.unwrap().reason.as_deref(),
            Some("machine_session_limit_reached")
        );
    }

    #[cfg(unix)]
    #[test]
    fn owned_process_enforces_request_policy_deadline_and_output_bound() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let script = executable(
            dir.path(),
            "import sys,json,os\nr=json.load(sys.stdin)\nassert r=={'payloadVersion':1,'limit':2000}\nassert os.environ['MAGPIE_NO_ACCOUNTS']=='1'\nassert sys.argv[1]=='--profile'\nprint('bounded')",
        );
        assert_eq!(
            read_process(&script, &profile, Duration::from_secs(2)).unwrap(),
            b"bounded\n"
        );
        executable(dir.path(), "import time\ntime.sleep(3)");
        let start = Instant::now();
        assert_eq!(
            read_process(&script, &profile, Duration::from_millis(50)),
            Err("magpie_session_reader_timed_out")
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        executable(
            dir.path(),
            "import sys\nsys.stdout.buffer.write(b'x'*(17*1024*1024))",
        );
        assert_eq!(
            read_process(&script, &profile, Duration::from_secs(3)),
            Err("magpie_session_reader_payload_too_large")
        );
    }

    #[cfg(unix)]
    #[test]
    fn helper_timeout_and_leader_exit_end_only_the_owned_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("escaped-child");
        let child = format!(
            "import time,pathlib;time.sleep(0.4);pathlib.Path({:?}).write_text('escaped')",
            marker.to_string_lossy()
        );
        for early_exit in [false, true] {
            let script = executable(
                dir.path(),
                &format!(
                    "import subprocess,sys,time\nsubprocess.Popen([sys.executable,'-c',{:?}])\n{}",
                    child,
                    if early_exit {
                        "raise SystemExit(0)"
                    } else {
                        "time.sleep(5)"
                    }
                ),
            );
            let result = read_process(
                &script,
                &dir.path().join("profile"),
                Duration::from_millis(100),
            );
            if early_exit {
                assert!(result.is_ok());
            } else {
                assert_eq!(result, Err("magpie_session_reader_timed_out"));
            }
            std::thread::sleep(Duration::from_millis(500));
            assert!(
                !marker.exists(),
                "an owned descendant survived request completion"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn reader_failure_retains_authoritative_capabilities_from_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let store = LifecycleStore::open_path(&dir.path().join("cache.db")).unwrap();
        parse_scan(&serde_json::to_vec(&payload()).unwrap(), &store).unwrap();
        drop(store);
        let reopened = LifecycleStore::open_path(&dir.path().join("cache.db")).unwrap();
        let script = executable(dir.path(), "raise SystemExit(17)");
        let reader = MagpieSessionReader::new(script, dir.path().join("profile")).unwrap();
        let response = merge_machine_sessions("owner", vec![], reader.scan(&reopened));
        assert_eq!(response.sessions.len(), 1);
        assert!(response.sessions[0].resume_command.is_none());
        assert_eq!(
            response.observation.unwrap().reason.as_deref(),
            Some("magpie_session_reader_failed")
        );
        assert!(response.inventory_stale);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn actual_reader_process_reaches_machines_router_without_owner_or_resume_substitution() {
        use crate::{
            AppState, EventBus, FakeSessionService, SqliteChatStore, api_router,
            hosts::HostRegistry,
        };
        use axum::{body::Body, http::Request};
        use http_body_util::BodyExt;
        use std::sync::Arc;
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
        let data = payload().to_string();
        let script = executable(
            dir.path(),
            &format!(
                "import sys,json,os\njson.load(sys.stdin)\nassert os.environ['MAGPIE_NO_ACCOUNTS']=='1'\nopen(sys.argv[2]+'.calls','a').write('read\\n')\nprint({})",
                serde_json::to_string(&data).unwrap()
            ),
        );
        let reader = MagpieSessionReader::new(script, dir.path().join("profile")).unwrap();
        let hosts = Arc::new(HostRegistry::with_local_host().with_magpie_sessions(reader));
        let mut peer = hosts.get_host("local").unwrap();
        peer.host_id = "peer".into();
        peer.is_this_host = false;
        hosts.upsert_host(peer);
        let events = EventBus::new(16);
        let app = api_router(
            AppState::new(
                Arc::new(SqliteChatStore::open_in_memory().unwrap()),
                Arc::new(FakeSessionService::new(events.clone())),
                events,
            )
            .with_hosts(hosts),
        );
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/machines/local/sessions")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let body: serde_json::Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let value = &body;
        assert_eq!(value["machineId"], "local");
        assert_eq!(value["sessions"][0]["machineId"], "local");
        assert!(value["sessions"][0]["resumeCommand"].is_null());
        assert_eq!(value["observation"]["source"], "magpie_session_library");
        assert_eq!(value["observation"]["status"], "partial");
        assert_eq!(value["staleProviders"].as_array().unwrap().len(), 6);
        let remote = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/machines/peer/sessions")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(remote.status(), 200);
        let remote: serde_json::Value =
            serde_json::from_slice(&remote.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(remote["sessions"].as_array().unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("profile.calls")).unwrap(),
            "read\n",
            "remote owner must not invoke this machine's reader"
        );
    }
}
