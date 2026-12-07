//! Read-only access to an already-running Codex daemon and its native queue.
//!
//! This module owns only provider-native rules: what a valid Codex session
//! source is, how to reach the shared daemon, how to verify the loaded thread
//! and how to submit or reconcile one queued message. Durable claims, receipts,
//! session ownership, authorization and routing stay with the Node/core.
//!
//! [`CodexSourceIdentity`] is deliberately a small provider value, not the
//! stateful `pharos-session` binding: this crate must never depend on the
//! session store.

use crate::resolve::resolve_codex_executable;
use crate::transport::{AppServerTransport, DaemonProxyAppServer, StdioAppServer};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Provider-native identity of one Codex session source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexSourceIdentity {
    pub native_id: String,
    pub home: PathBuf,
    pub source_path: PathBuf,
    pub cwd: PathBuf,
}

impl CodexSourceIdentity {
    /// Validate a discovered source against the Codex home.
    ///
    /// Returns the same provider reason codes the core maps to API errors:
    /// `sourceUnsupported` (wrong id shape), `sourceUnavailable` (missing or
    /// unresolvable path) and `sourceMismatch` (source outside the Codex home).
    pub fn validated(
        native_id: String,
        home: PathBuf,
        source_path: PathBuf,
        cwd: PathBuf,
    ) -> Result<Self, &'static str> {
        if uuid::Uuid::parse_str(&native_id).is_err() {
            return Err("sourceUnsupported");
        }
        let home = home.canonicalize().map_err(|_| "sourceUnavailable")?;
        let source = source_path
            .canonicalize()
            .map_err(|_| "sourceUnavailable")?;
        if !under_sessions(&home, &source) {
            return Err("sourceMismatch");
        }
        let cwd = cwd.canonicalize().map_err(|_| "sourceUnavailable")?;
        Ok(Self {
            native_id,
            home,
            source_path: source,
            cwd,
        })
    }

    fn verify_paths(&self) -> Result<(), &'static str> {
        let home = self.home.canonicalize().map_err(|_| "sourceUnavailable")?;
        let source = self
            .source_path
            .canonicalize()
            .map_err(|_| "sourceUnavailable")?;
        let cwd = self.cwd.canonicalize().map_err(|_| "sourceUnavailable")?;
        if home != self.home
            || source != self.source_path
            || cwd != self.cwd
            || !under_sessions(&home, &source)
        {
            return Err("sourceMismatch");
        }
        Ok(())
    }
}

/// Codex home used for daemon discovery (`PHAROS_CODEX_HOME`, then `~/.codex`).
pub fn codex_home() -> Result<PathBuf, &'static str> {
    std::env::var_os("PHAROS_CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|value| PathBuf::from(value).join(".codex")))
        .ok_or("sourceUnavailable")
}

fn under_sessions(home: &Path, source: &Path) -> bool {
    source.starts_with(home.join("sessions")) || source.starts_with(home.join("archived_sessions"))
}

fn verify_environment(identity: &CodexSourceIdentity) -> Result<PathBuf, &'static str> {
    if uuid::Uuid::parse_str(&identity.native_id).is_err() {
        return Err("sourceUnsupported");
    }
    identity.verify_paths()?;
    resolve_codex_executable().map_err(|_| "daemonUnavailable")
}

/// Connect to the already-running Codex daemon and verify the thread identity.
///
/// Never starts a daemon and never resumes a thread.
pub fn connect(identity: &CodexSourceIdentity) -> Result<DaemonProxyAppServer, &'static str> {
    let exe = verify_environment(identity)?;
    let env = [("CODEX_HOME".to_owned(), identity.home.to_string_lossy().into_owned())];
    let mut rpc =
        DaemonProxyAppServer::connect_existing_with_env(&exe, &env).map_err(|_| "daemonUnavailable")?;
    rpc.request(
        json!("pharos-init"),
        "initialize",
        json!({"clientInfo":{"name":"pharos","version":"1"},"capabilities":{"experimentalApi":true}}),
    )
    .map_err(|_| "daemonUnavailable")?;
    rpc.notify("initialized", json!({})).map_err(|_| "daemonUnavailable")?;
    verify(&mut rpc, identity)?;
    Ok(rpc)
}

/// Read-only identity probe; it does not resume a thread or determine ownership.
pub fn verify_dormant_source(identity: &CodexSourceIdentity) -> Result<(), &'static str> {
    if !crate::codex::source_bound_version_supported() {
        return Err("unsupportedCodexVersion");
    }
    if uuid::Uuid::parse_str(&identity.native_id).is_err() {
        return Err("sourceMismatch");
    }
    // The dormant probe accepts the live sessions root only; archived sources
    // remain a separate, unreleased case.
    let home = identity.home.canonicalize().map_err(|_| "sourceUnavailable")?;
    let source = identity
        .source_path
        .canonicalize()
        .map_err(|_| "sourceUnavailable")?;
    let cwd = identity.cwd.canonicalize().map_err(|_| "sourceUnavailable")?;
    if home != identity.home
        || source != identity.source_path
        || cwd != identity.cwd
        || !source.starts_with(home.join("sessions"))
    {
        return Err("sourceMismatch");
    }
    let exe = resolve_codex_executable().map_err(|_| "sourceUnavailable")?;
    let env = [("CODEX_HOME".to_owned(), identity.home.to_string_lossy().into_owned())];
    let mut rpc = StdioAppServer::connect_with_env_timeout(&exe, Some(&env), Duration::from_secs(5))
        .map_err(|_| "sourceUnavailable")?;
    let result = rpc.request(
        json!("pharos-source"),
        "thread/read",
        json!({"threadId": identity.native_id, "includeTurns": false}),
    );
    rpc.close();
    let response = result.map_err(|_| "sourceUnavailable")?;
    verify_dormant_metadata(identity, &response)
}

fn verify_dormant_metadata(
    identity: &CodexSourceIdentity,
    response: &Value,
) -> Result<(), &'static str> {
    let thread = response.get("thread").ok_or("sourceUnavailable")?;
    let matches_path = |key: &str, expected: &Path| {
        thread
            .get(key)
            .and_then(Value::as_str)
            .and_then(|value| Path::new(value).canonicalize().ok())
            .as_deref()
            == Some(expected)
    };
    if thread.get("id").and_then(Value::as_str) != Some(identity.native_id.as_str())
        || !matches_path("path", &identity.source_path)
        || !matches_path("cwd", &identity.cwd)
    {
        return Err("sourceMismatch");
    }
    Ok(())
}

fn verify(
    rpc: &mut dyn AppServerTransport,
    identity: &CodexSourceIdentity,
) -> Result<(), &'static str> {
    let metadata = rpc
        .request(
            json!("pharos-read"),
            "thread/read",
            json!({"threadId": identity.native_id, "includeTurns": false}),
        )
        .map_err(|_| "sourceUnavailable")?;
    let thread = metadata.get("thread").ok_or("sourceUnavailable")?;
    let matches_path = |key: &str, expected: &Path| {
        thread
            .get(key)
            .and_then(Value::as_str)
            .and_then(|value| Path::new(value).canonicalize().ok())
            .as_deref()
            == Some(expected)
    };
    if thread.get("id").and_then(Value::as_str) != Some(identity.native_id.as_str())
        || !matches_path("path", &identity.source_path)
        || !matches_path("cwd", &identity.cwd)
    {
        return Err("sourceMismatch");
    }
    let mut cursor: Option<String> = None;
    let mut found = false;
    for _ in 0..5 {
        let loaded = rpc
            .request(
                json!("pharos-loaded"),
                "thread/loaded/list",
                json!({"limit":100,"cursor":cursor}),
            )
            .map_err(|_| "daemonUnavailable")?;
        let ids = loaded
            .get("data")
            .and_then(Value::as_array)
            .ok_or("daemonUnavailable")?;
        if ids
            .iter()
            .any(|id| id.as_str() == Some(identity.native_id.as_str()))
        {
            found = true;
            break;
        }
        cursor = match loaded.get("nextCursor") {
            None | Some(Value::Null) => return Err("threadNotLoaded"),
            Some(Value::String(value)) if !value.is_empty() && value.len() <= 4096 => {
                Some(value.clone())
            }
            _ => return Err("daemonUnavailable"),
        };
    }
    if !found {
        return Err("loadedListTruncated");
    }
    let queue = rpc
        .request(
            json!("pharos-queue-list"),
            "thread/queue/list",
            json!({"threadId": identity.native_id, "limit": 1}),
        )
        .map_err(|_| "queueUnavailable")?;
    if !queue.get("data").is_some_and(Value::is_array) {
        return Err("queueUnavailable");
    }
    Ok(())
}

/// Submit one text into the native queue under a caller-owned client id.
///
/// Returns the provider submission id only when the daemon echoes the exact
/// client id back; an unknown result stays `None` and must never be resent.
pub fn submit(
    rpc: &mut dyn AppServerTransport,
    identity: &CodexSourceIdentity,
    text: &str,
    client_id: &str,
) -> Option<String> {
    let result = rpc
        .request(
            json!("pharos-queue-add"),
            "thread/queue/add",
            json!({"threadId": identity.native_id, "input":[{"type":"text","text":text}], "clientUserMessageId": client_id}),
        )
        .ok()?;
    if result
        .pointer("/queuedSubmission/clientUserMessageId")
        .and_then(Value::as_str)
        != Some(client_id)
    {
        return None;
    }
    result
        .pointer("/queuedSubmission/id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 256)
        .map(str::to_owned)
}

/// Find the provider submission for a client id without submitting anything.
pub fn find_queued(
    rpc: &mut dyn AppServerTransport,
    identity: &CodexSourceIdentity,
    client_id: &str,
) -> Option<String> {
    let mut cursor: Option<String> = None;
    for _ in 0..5 {
        let result = rpc
            .request(
                json!("pharos-queue-reconcile"),
                "thread/queue/list",
                json!({"threadId": identity.native_id, "limit":100, "cursor":cursor}),
            )
            .ok()?;
        for item in result.get("data")?.as_array()? {
            if item.get("clientUserMessageId").and_then(Value::as_str) == Some(client_id) {
                return item
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty() && value.len() <= 256)
                    .map(str::to_owned);
            }
        }
        cursor = match result.get("nextCursor") {
            Some(Value::String(value)) if !value.is_empty() && value.len() <= 4096 => {
                Some(value.clone())
            }
            _ => return None,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::RecordedAppServer;

    fn identity(root: &Path) -> CodexSourceIdentity {
        let source = root.join("rollout.jsonl");
        std::fs::write(&source, "").unwrap();
        let source = source.canonicalize().unwrap();
        let cwd = root.canonicalize().unwrap();
        CodexSourceIdentity {
            native_id: "native".into(),
            home: cwd.clone(),
            source_path: source,
            cwd,
        }
    }

    #[test]
    fn dormant_metadata_requires_same_native_source_and_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let identity = identity(dir.path());
        let path = identity.source_path.display().to_string();
        let cwd = identity.cwd.display().to_string();
        assert!(
            verify_dormant_metadata(
                &identity,
                &json!({"thread":{"id":"native","path":path,"cwd":cwd}})
            )
            .is_ok()
        );
        assert_eq!(
            verify_dormant_metadata(
                &identity,
                &json!({"thread":{"id":"other","path":path,"cwd":cwd}})
            ),
            Err("sourceMismatch")
        );
        assert_eq!(
            verify_dormant_metadata(
                &identity,
                &json!({"thread":{"id":"native","path":path,"cwd":path}})
            ),
            Err("sourceMismatch")
        );
        assert_eq!(
            verify_dormant_metadata(
                &identity,
                &json!({"thread":{"id":"native","path":cwd,"cwd":cwd}})
            ),
            Err("sourceMismatch")
        );
    }

    #[test]
    fn queue_requires_matching_loaded_source_and_supported_list() {
        let dir = tempfile::tempdir().unwrap();
        let identity = identity(dir.path());
        let path = identity.source_path.display().to_string();
        let cwd = identity.cwd.display().to_string();
        let mut rpc = RecordedAppServer::new()
            .respond("thread/read", json!({"thread":{"id":"native","path":path,"cwd":cwd}}))
            .respond("thread/loaded/list", json!({"data":["native"]}))
            .respond("thread/queue/list", json!({"data":[]}))
            .respond(
                "thread/queue/add",
                json!({"queuedSubmission":{"id":"accepted","clientUserMessageId":"client"}}),
            );
        verify(&mut rpc, &identity).unwrap();
        assert_eq!(submit(&mut rpc, &identity, "hello", "client").as_deref(), Some("accepted"));
        assert_eq!(
            rpc.methods(),
            ["thread/read", "thread/loaded/list", "thread/queue/list", "thread/queue/add"]
        );
        let mut bad_ack = RecordedAppServer::new()
            .respond(
                "thread/queue/add",
                json!({"queuedSubmission":{"id":"accepted","clientUserMessageId":"wrong"}}),
            );
        assert!(submit(&mut bad_ack, &identity, "hello", "client").is_none());
        let mut wrong = RecordedAppServer::new()
            .respond("thread/read", json!({"thread":{"id":"other","path":path,"cwd":cwd}}));
        assert_eq!(verify(&mut wrong, &identity), Err("sourceMismatch"));
        assert_eq!(wrong.methods(), ["thread/read"]);
        let mut not_loaded = RecordedAppServer::new()
            .respond("thread/read", json!({"thread":{"id":"native","path":path,"cwd":cwd}}))
            .respond("thread/loaded/list", json!({"data":[]}));
        assert_eq!(verify(&mut not_loaded, &identity), Err("threadNotLoaded"));
    }

    #[test]
    fn source_identity_requires_a_uuid_and_a_path_under_the_codex_home() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("codex");
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        let source = home.join("sessions").join("rollout.jsonl");
        std::fs::write(&source, "").unwrap();
        let outside = root.path().join("elsewhere.jsonl");
        std::fs::write(&outside, "").unwrap();
        let native = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            CodexSourceIdentity::validated("not-a-uuid".into(), home.clone(), source.clone(), root.path().into()),
            Err("sourceUnsupported")
        );
        assert_eq!(
            CodexSourceIdentity::validated(native.clone(), home.clone(), outside, root.path().into()),
            Err("sourceMismatch")
        );
        assert!(
            CodexSourceIdentity::validated(native, home, source, root.path().into()).is_ok()
        );
    }
}
