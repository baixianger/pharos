//! Local Node Session reads and live-only sends over the existing owner transport.
use serde_json::{Value, json};
use std::{collections::HashMap, path::PathBuf, io::{Read, Write}};
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionRow {
    pub id: String,
    pub title: String,
    pub project: String,
    pub provider: String,
    pub updated_at: String,
}
#[derive(Clone, Debug)]
pub(crate) struct LocalInventory {
    pub machine_id: String,
    pub machine_name: String,
    pub rows: Vec<SessionRow>,
    pub stale: bool,
}

pub(crate) fn validate_pending_size(machine: &str, session: &str, text: &str, transport: &str) -> Result<(), String> {
    let value = json!({"machineId":machine,"sessionId":session,"requestId":"00000000-0000-4000-8000-000000000000","text":text,"transport":transport,"createdAtMs":i64::MAX});
    let bytes = serde_json::to_vec(&value).map_err(|_| "Cannot save pending Session send")?;
    if bytes.len() > 32768 { return Err("Session message is too large to save safely".into()); }
    Ok(())
}
pub(crate) struct LocalNode {
    options: HashMap<String, String>,
}
impl LocalNode {
    pub(crate) fn installed() -> Result<Self, String> {
        let root = if let Some(value) = std::env::var_os("PHAROS_NODE_HOME") {
            PathBuf::from(value)
        } else {
            #[cfg(target_os = "macos")]
            {
                PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?)
                    .join("Library/Application Support/PharosNode")
            }
            #[cfg(windows)]
            {
                PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?)
                    .join("PharosNode")
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                match std::env::var_os("XDG_STATE_HOME") {
                    Some(value) => PathBuf::from(value).join("pharos-node"),
                    None => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?)
                        .join(".local/state/pharos-node"),
                }
            }
        };
        if !root.is_absolute() {
            return Err("Node directory must be absolute".into());
        }
        let token = root.join("owner-token");
        let options = HashMap::from([
            ("--base-url".into(), "http://127.0.0.1:18790".into()),
            (
                "--owner-token-file".into(),
                token.to_str().ok_or("Invalid Node token path")?.to_owned(),
            ),
        ]);
        Ok(Self { options })
    }
    pub(crate) fn stream_token_file(&self) -> PathBuf { PathBuf::from(&self.options["--owner-token-file"]) }
    fn get(&self, parts: &[&str]) -> Result<Value, String> {
        let path = parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        crate::owner_api::request("GET", &path, json!({}), &self.options).map_err(|(_, e)| e)
    }
    fn pending_path(&self) -> Result<PathBuf, String> {
        let token = PathBuf::from(&self.options["--owner-token-file"]);
        let root = token.parent().ok_or("Invalid Node directory")?;
        pharos_platform::verify_private_dir(root).map_err(|_| "Node directory is not private")?;
        Ok(root.join("tui-session-pending.json"))
    }
    fn pending_lock(&self) -> Result<std::fs::File, String> {
        let pending = self.pending_path()?;
        let path = pending.with_file_name("tui-session-pending.lock");
        let file = match pharos_platform::create_private_file(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => pharos_platform::open_private_file(&path).map_err(|_| "Cannot open Session lock")?,
            Err(_) => return Err("Cannot create Session lock".into()),
        };
        file.try_lock().map_err(|_| "Another TUI is handling a Session send")?;
        Ok(file)
    }
    fn verify_machine(&self, machine: &str) -> Result<(), String> {
        if self.local_host()?["hostId"] != machine { return Err("Node identity changed; pending send requires inspection".into()); }
        Ok(())
    }
    pub(crate) fn pending(&self) -> Result<Option<Value>, String> {
        let path = self.pending_path()?;
        let mut file = match pharos_platform::open_private_file(&path) { Ok(file) => file, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None), Err(_) => return Err("Cannot read pending Session send".into()) };
        let mut bytes = Vec::new(); std::io::Read::by_ref(&mut file).take(32769).read_to_end(&mut bytes).map_err(|_| "Cannot read pending Session send")?;
        if bytes.len() > 32768 { return Err("Invalid pending Session send".into()); }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| "Invalid pending Session send")?;
        for field in ["machineId", "sessionId", "requestId", "text"] { if value[field].as_str().filter(|s| !s.is_empty()).is_none() { return Err("Invalid pending Session send".into()); } }
        Ok(Some(value))
    }
    pub(crate) fn session_config(&self, session: &str) -> Result<Value, String> {
        self.get(&["sessions", session, "config"])
    }
    pub(crate) fn patch_session_config(&self, session: &str, body: Value) -> Result<Value, String> {
        let path = ["sessions", session, "config"].map(str::to_string);
        crate::owner_api::request("PATCH", &path, body, &self.options).map_err(|(_, e)| e)?;
        self.session_config(session)
    }
    pub(crate) fn send_once(&self, machine: &str, session: &str, text: &str, transport: &str) -> Result<Value, (bool, String)> {
        let mut persisted = false;
        let result: Result<Value, String> = (|| {
        if !matches!(transport, "live" | "nativeQueue" | "dormant" | "nativeCommand") { return Err("Unsupported Session delivery mode".into()); }
        let request_id = uuid::Uuid::new_v4().to_string();
        let pending = json!({"machineId":machine,"sessionId":session,"requestId":request_id,"text":text,"transport":transport,"createdAtMs":time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000});
        let bytes = serde_json::to_vec(&pending).map_err(|_| "Cannot save pending Session send")?;
        if bytes.len() > 32768 { return Err("Session message is too large to save safely".into()); }
        let _lock = self.pending_lock()?;
        self.verify_machine(machine)?;
        let path = self.pending_path()?;
        let mut file = pharos_platform::create_private_file(&path).map_err(|_| "Previous Session send is pending; check its receipt")?;
        persisted = true;
        file.write_all(&bytes).and_then(|_| file.sync_all()).map_err(|_| "Cannot save pending Session send")?;
        #[cfg(unix)] std::fs::File::open(path.parent().ok_or("Invalid pending path")?).and_then(|d| d.sync_all()).map_err(|_| "Cannot sync pending Session send")?;
        let parts = match transport { "live" => ["sessions", session, "messages", "live"], "nativeQueue" => ["sessions", session, "queue", "native"], "dormant" => ["sessions", session, "messages", "live"], "nativeCommand" => ["sessions", session, "commands", "native"], _ => unreachable!() }.map(str::to_string);
        let mut body = json!({"text":text,"requestId":request_id});
        if transport == "dormant" { body["resumeSourceBound"] = json!(true); }
        crate::owner_api::request("POST", &parts, body, &self.options).map_err(|(_, e)| e)
        })();
        result.map_err(|e| (persisted, e))
    }
    pub(crate) fn pending_receipt(&self, machine: &str) -> Result<Value, String> {
        let _lock = self.pending_lock()?;
        self.verify_machine(machine)?;
        let pending = self.pending()?.ok_or("No pending Session send")?;
        if pending["machineId"] != machine { return Err("Pending send belongs to another Node identity".into()); }
        let session = pending["sessionId"].as_str().ok_or("Invalid pending Session send")?;
        let id = pending["requestId"].as_str().ok_or("Invalid pending Session send")?;
        let transport = pending.get("transport").and_then(Value::as_str).unwrap_or("live");
        let receipt = match transport {
            "live" | "dormant" | "nativeCommand" => self.get(&["sessions", session, "requests", id])?,
            "nativeQueue" => match self.get(&["sessions", session, "queue", "native", "requests", id]) {
                Ok(receipt) => receipt,
                Err(error) if error.starts_with("HTTP 404:") => json!({"sessionId": session, "requestId": id, "state": "unknown"}),
                Err(error) => return Err(error),
            },
            _ => return Err("Invalid pending delivery mode".into()),
        };
        if receipt["sessionId"] != session || receipt["requestId"] != id { return Err("Receipt identity mismatch".into()); }
        let confirmed = match transport { "live" | "dormant" | "nativeCommand" => receipt["state"] == "terminal" && matches!(receipt["turn"]["status"].as_str(), Some("completed" | "failed" | "cancelled")), "nativeQueue" => receipt["state"] == "queued", _ => false };
        let not_dispatched = matches!(transport, "live" | "dormant" | "nativeCommand") && receipt["state"] == "not_dispatched";
        if confirmed || not_dispatched {
            if transport == "nativeQueue" { self.save_queued(&pending, &receipt)?; }
            let path = self.pending_path()?;
            std::fs::remove_file(&path).map_err(|_| "Cannot clear pending Session send")?;
            #[cfg(unix)] std::fs::File::open(path.parent().ok_or("Invalid pending path")?).and_then(|d| d.sync_all()).map_err(|_| "Cannot sync pending Session send")?;
        }
        Ok(json!({"receipt": receipt, "pending": pending}))
    }
    fn save_queued(&self, pending: &Value, receipt: &Value) -> Result<(), String> {
        let scope = format!("{}\0{}",pending["machineId"].as_str().ok_or("Invalid queue machine")?,pending["sessionId"].as_str().ok_or("Invalid queue Session")?);
        let root = self.pending_path()?.parent().ok_or("Invalid Node directory")?.join("tui-queued").join(hex::encode(Sha256::digest(scope.as_bytes())));
        pharos_platform::create_private_dir(&root).map_err(|_| "Cannot save queue receipt")?;
        let id = pending["requestId"].as_str().and_then(|v| uuid::Uuid::parse_str(v).ok()).ok_or("Invalid queue request")?;
        let path = root.join(format!("{id}.json"));
        let record = json!({"pending":pending,"receipt":receipt});
        let bytes=serde_json::to_vec(&record).map_err(|_|"Cannot save queue receipt")?;
        if path.exists() { let mut f=pharos_platform::open_private_file(&path).map_err(|_|"Cannot read queue receipt")?;let mut existing=Vec::new();Read::by_ref(&mut f).take(65537).read_to_end(&mut existing).map_err(|_|"Cannot read queue receipt")?;if existing.len()>65536 || existing!=bytes {return Err("Queue receipt changed".into());} }
        else {
            let temp=root.join(format!(".{}.tmp",uuid::Uuid::new_v4()));
            let write=(|| { let mut f=pharos_platform::create_private_file(&temp).map_err(|_|"Cannot save queue receipt")?;f.write_all(&bytes).and_then(|_|f.sync_all()).map_err(|_|"Cannot save queue receipt")?;drop(f);std::fs::rename(&temp,&path).map_err(|_|"Cannot save queue receipt")?;Ok::<(),&str>(()) })();
            if write.is_err(){let _=std::fs::remove_file(temp);}write?;
        }
        #[cfg(unix)] std::fs::File::open(&root).and_then(|f| f.sync_all()).map_err(|_|"Cannot sync queue receipt")?;
        Ok(())
    }
    pub(crate) fn queued(&self, machine:&str, session:&str) -> Result<(Vec<Value>,usize),String> {
        self.verify_machine(machine)?;
        let scope=format!("{machine}\0{session}");
        let root=self.pending_path()?.parent().ok_or("Invalid Node directory")?.join("tui-queued").join(hex::encode(Sha256::digest(scope.as_bytes())));
        if !root.exists() { return Ok((Vec::new(),0)); }
        pharos_platform::verify_private_dir(&root).map_err(|_|"Cannot read queue receipts")?;
        let mut recent=Vec::new();let mut total=0usize;
        for entry in std::fs::read_dir(root).map_err(|_|"Cannot read queue receipts")? {
            let entry=entry.map_err(|_|"Cannot read queue receipts")?;let name=entry.file_name();let name=name.to_string_lossy();
            if name.strip_suffix(".json").and_then(|x|uuid::Uuid::parse_str(x).ok()).is_none() {continue}
            total=total.saturating_add(1);let modified=entry.metadata().and_then(|m|m.modified()).unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            recent.push((modified,entry.path())); recent.sort_by(|a,b|b.0.cmp(&a.0));recent.truncate(10);
        }
        let mut rows=Vec::new(); for (_,path) in recent.into_iter().rev() {
            let mut f=pharos_platform::open_private_file(&path).map_err(|_|"Cannot read queue receipt")?;let mut bytes=Vec::new();Read::by_ref(&mut f).take(65537).read_to_end(&mut bytes).map_err(|_|"Cannot read queue receipt")?;if bytes.len()>65536{return Err("Invalid queue receipt".into())}
            let row:Value=serde_json::from_slice(&bytes).map_err(|_|"Invalid queue receipt")?;
            if row["pending"]["machineId"]!=machine || row["pending"]["sessionId"]!=session {return Err("Queue receipt identity mismatch".into())} rows.push(row);
        } Ok((rows,total))
    }
    pub(crate) fn queue_receipt(&self, machine:&str, session:&str, id:&str) -> Result<Value,String> {
        let _lock=self.pending_lock()?;self.verify_machine(machine)?;
        let receipt=match self.get(&["sessions",session,"queue","native","requests",id]) { Ok(v)=>v, Err(e) if e.starts_with("HTTP 404:")=>json!({"sessionId":session,"requestId":id,"state":"unknown"}),Err(e)=>return Err(e) };
        if receipt["sessionId"]!=session || receipt["requestId"]!=id { return Err("Receipt identity mismatch".into()); }
        Ok(receipt)
    }
    pub(crate) fn forget_pending(&self, scope: &[String; 4]) -> Result<(), String> {
        let _lock = self.pending_lock()?;
        self.verify_machine(&scope[0])?;
        let pending = self.pending()?.ok_or("Pending send changed")?;
        if pending["machineId"] != scope[0] || pending["sessionId"] != scope[1] || pending["requestId"] != scope[2] || pending.get("transport").and_then(Value::as_str).unwrap_or("live") != scope[3] { return Err("Pending send changed; check receipt again".into()); }
        let path = self.pending_path()?;
        std::fs::remove_file(&path).map_err(|_| "Cannot forget pending Session send")?;
        #[cfg(unix)] std::fs::File::open(path.parent().ok_or("Invalid pending path")?).and_then(|d| d.sync_all()).map_err(|_| "Cannot sync pending Session send")?;
        Ok(())
    }
    pub(crate) fn progress(&self, session: &str) -> Result<Value, String> {
        if session.is_empty() || session == "." || session == ".." || session.starts_with("peer:") || session.chars().any(char::is_control) { return Err("Invalid local Session ID".into()); }
        self.get(&["sessions", session, "progress"])
    }
    pub(crate) fn delivery_options(&self, session: &str) -> Result<Value, String> {
        if session.is_empty() || session == "." || session == ".." || session.starts_with("peer:") || session.chars().any(char::is_control) { return Err("Invalid local Session ID".into()); }
        self.get(&["sessions", session, "delivery-options"])
    }
    pub(crate) fn create_browse(&self, host: &str, path: Option<&str>) -> Result<Value, String> {
        let parts = ["hosts", host, "fs"].map(str::to_string);
        let query = path.map(|p| vec![("path", p)]).unwrap_or_default();
        crate::owner_api::request_with_query("GET", &parts, json!({}), &self.options, &query)
            .map_err(|(_, e)| e)
    }
    pub(crate) fn create_worktrees(&self, host: &str, repo: &str) -> Result<Value, String> {
        let parts = ["hosts", host, "worktrees"].map(str::to_string);
        crate::owner_api::request_with_query(
            "GET",
            &parts,
            json!({}),
            &self.options,
            &[("repoPath", repo)],
        )
        .map_err(|(_, e)| e)
    }
    pub(crate) fn create_agents(&self, host: &str) -> Result<Value, String> {
        self.get(&["hosts", host, "agents"])
    }
    pub(crate) fn create_session(
        &self,
        request: &pharos_api::CreateSessionRequest,
    ) -> Result<Value, String> {
        let body = serde_json::to_value(request).map_err(|_| "Invalid creation request")?;
        crate::owner_api::request("POST", &["sessions".into()], body, &self.options)
            .map_err(|(_, e)| e)
    }
    pub(crate) fn resolve_server_node(&self, origin: &str, tenant: &str, node: &str) -> Result<String, String> {
        let path = ["node", "directory", "resolve-node"].map(str::to_string);
        let value = crate::owner_api::request_with_timeout("POST", &path, json!({"serverOrigin":origin,"tenantId":tenant,"serverNodeId":node}), &self.options, std::time::Duration::from_secs(8)).map_err(|(_, e)| e)?;
        value["localNodeId"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| "Invalid local identity".into())
    }
    pub(crate) fn lan_discover(&self) -> Result<Value, String> {
        let path = ["node", "lan", "discovery"].map(str::to_string);
        crate::owner_api::request("POST", &path, json!({"waitMs": 1000}), &self.options)
            .map_err(|(_, e)| e)?;
        self.get(&["node", "lan", "peers"])
    }
    pub(crate) fn lan_sessions(&self, id: &str) -> Result<Value, String> {
        self.get(&["node", "lan", "peers", id, "sessions"])
    }
    pub(crate) fn lan_usage(&self, id: &str) -> Result<Value, String> {
        self.get(&["node", "lan", "peers", id, "usage"])
    }
    pub(crate) fn lan_history(&self, id: &str, session: &str) -> Result<Value, String> {
        self.get(&["node", "lan", "peers", id, "sessions", session, "history"])
    }
    pub(crate) fn local_host(&self) -> Result<Value, String> {
        self.get(&["hosts", "local"])
    }
    pub(crate) fn machine_usage(&self, refresh: bool) -> Result<Value, String> {
        let path = ["machines", "local", "usage"].map(str::to_string);
        let query: &[(&str, &str)] = if refresh { &[("refresh", "1")] } else { &[] };
        crate::owner_api::request_with_query("GET", &path, json!({}), &self.options, query)
            .map_err(|(_, e)| e)
    }
    pub(crate) fn inventory(&self) -> Result<LocalInventory, String> {
        let hosts = self.get(&["hosts"])?;
        let candidates = hosts["hosts"]
            .as_array()
            .ok_or("Invalid local Node response")?
            .iter()
            .filter(|h| h["isThisHost"] == true)
            .collect::<Vec<_>>();
        if candidates.len() != 1 {
            return Err("Local Node identity unavailable".into());
        }
        let host = candidates[0];
        let id = host["hostId"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or("Invalid local Node identity")?;
        let name = host["displayName"]
            .as_str()
            .filter(|v| !v.is_empty())
            .unwrap_or(id);
        let value = self.get(&["machines", id, "sessions"])?;
        if value["machineId"] != id {
            return Err("Local Node identity mismatch".into());
        }
        Ok(LocalInventory {
            machine_id: id.into(),
            machine_name: name.into(),
            rows: parse_rows(&value)?,
            stale: value["inventoryStale"] == true,
        })
    }
    pub(crate) fn history(&self, id: &str) -> Result<Value, String> {
        if id.is_empty()
            || id == "."
            || id == ".."
            || id.starts_with("peer:")
            || id.chars().any(char::is_control)
        {
            return Err("Invalid local Session ID".into());
        }
        self.history_page(id, None)
    }
    pub(crate) fn history_page(&self, id: &str, cursor: Option<&str>) -> Result<Value, String> {
        if id.is_empty() || id == "." || id == ".." || id.starts_with("peer:") || id.chars().any(char::is_control) { return Err("Invalid local Session ID".into()); }
        let path = ["sessions", id, "history-page"].map(str::to_string);
        let mut query = vec![("limit", "30")];
        if let Some(cursor) = cursor { query.push(("cursor", cursor)); }
        crate::owner_api::request_with_query("GET", &path, json!({}), &self.options, &query).map_err(|(_, e)| e)
    }
}
pub(crate) fn parse_rows(value: &Value) -> Result<Vec<SessionRow>, String> {
    let rows = value["sessions"]
        .as_array()
        .ok_or("Invalid local Session list")?;
    let mut parsed = Vec::new();
    for row in rows {
        if row["archived"] == true {
            continue;
        }
        let get = |key: &str| row[key].as_str().ok_or("Invalid local Session metadata");
        parsed.push(SessionRow {
            id: get("sessionId")?.into(),
            title: get("title")?.into(),
            project: get("workspacePath")?.into(),
            provider: get("agentType")?.into(),
            updated_at: row["updatedAt"].as_str().unwrap_or("").into(),
        });
    }
    parsed.sort_by(|a, b| {
        let timestamp = |s: &str| {
            OffsetDateTime::parse(s, &Rfc3339)
                .ok()
                .map(|v| v.unix_timestamp_nanos())
        };
        timestamp(&b.updated_at).cmp(&timestamp(&a.updated_at))
    });
    Ok(parsed)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queued_receipt_persists_unicode_and_request_identity_without_touching_pending() {
        let dir=tempfile::tempdir().unwrap();let root=dir.path().join("node");pharos_platform::create_private_dir(&root).unwrap();
        let node=LocalNode { options:HashMap::from([("--owner-token-file".into(),root.join("owner-token").to_string_lossy().to_string())]) };
        let request=uuid::Uuid::new_v4().to_string();let pending=json!({"machineId":"m","sessionId":"s","requestId":request,"text":"中文 🐈","transport":"nativeQueue","createdAtMs":123});
        let receipt=json!({"sessionId":"s","requestId":request,"state":"queued","submissionId":"sub-1"});
        node.save_queued(&pending,&receipt).unwrap();node.save_queued(&pending,&receipt).unwrap();
        let scope=hex::encode(Sha256::digest(b"m\0s"));let path=root.join("tui-queued").join(scope).join(format!("{request}.json"));let mut f=pharos_platform::open_private_file(&path).unwrap();let mut bytes=String::new();f.read_to_string(&mut bytes).unwrap();let saved:Value=serde_json::from_str(&bytes).unwrap();
        assert_eq!(saved["pending"]["text"],"中文 🐈");assert_eq!(saved["receipt"]["submissionId"],"sub-1");assert!(!node.pending_path().unwrap().exists());
    }
    #[test]
    fn native_command_not_dispatched_clears_pending_unknown_does_not() {
        use std::{io::{BufRead, BufReader}, net::TcpListener, thread};
        let dir = tempfile::tempdir().unwrap();
        let private = dir.path().join("node");
        pharos_platform::create_private_dir(&private).unwrap();
        let token = private.join("owner-token");
        pharos_platform::create_private_file(&token).unwrap().write_all(b"test-only-token").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for i in 0..4 {
                let (stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
                let mut reader = BufReader::new(stream);
                let mut first=String::new(); reader.read_line(&mut first).unwrap();
                loop { let mut line=String::new(); reader.read_line(&mut line).unwrap(); if line=="\r\n" { break; } }
                let response=if i%2==0 {
                    assert!(first.starts_with("GET /api/v1/hosts/local ")); json!({"hostId":"machine-1"})
                } else {
                    assert!(first.starts_with("GET /api/v1/sessions/session-1/requests/request-1 "));
                    json!({"sessionId":"session-1","requestId":"request-1","state":if i==1 {"unknown"} else {"not_dispatched"}})
                };
                let bytes=serde_json::to_vec(&response).unwrap();
                write!(reader.get_mut(),"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
                reader.get_mut().write_all(&bytes).unwrap();
            }
        });
        let node=LocalNode {options:HashMap::from([("--base-url".into(),format!("http://{addr}")),("--owner-token-file".into(),token.to_string_lossy().to_string())])};
        let value=json!({"machineId":"machine-1","sessionId":"session-1","requestId":"request-1","text":"/command","transport":"nativeCommand","createdAtMs":123});
        pharos_platform::create_private_file(&node.pending_path().unwrap()).unwrap().write_all(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(node.pending_receipt("machine-1").unwrap()["receipt"]["state"],"unknown");
        assert_eq!(node.pending().unwrap().unwrap()["text"],"/command");
        let resolved=node.pending_receipt("machine-1").unwrap();
        assert_eq!(resolved["receipt"]["state"],"not_dispatched");
        assert_eq!(resolved["pending"]["text"],"/command");
        assert!(node.pending().unwrap().is_none());
        server.join().unwrap();
    }
    #[test]
    fn lost_send_response_keeps_private_pending_and_receipt_completes_once() {
        use std::{io::{BufRead, BufReader}, net::TcpListener, thread};
        let dir = tempfile::tempdir().unwrap();
        let private = dir.path().join("node");
        pharos_platform::create_private_dir(&private).unwrap();
        let token = private.join("owner-token");
        pharos_platform::create_private_file(&token).unwrap().write_all(b"test-only-token").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let mut request_id = String::new();
            let mut posts = 0;
            for i in 0..5 {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut first = String::new(); reader.read_line(&mut first).unwrap();
                let mut length = 0;
                loop { let mut line = String::new(); reader.read_line(&mut line).unwrap(); if line == "\r\n" { break; } if let Some((name, value)) = line.split_once(':') { if name.eq_ignore_ascii_case("content-length") { length = value.trim().parse::<usize>().unwrap(); } } }
                let mut body = vec![0; length]; reader.read_exact(&mut body).unwrap();
                if i == 1 {
                    assert!(first.starts_with("POST /api/v1/sessions/session-1/messages/live "));
                    let value: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(value["text"], "test prompt");
                    request_id = value["requestId"].as_str().unwrap().to_string(); posts += 1;
                    continue; // Simulate commit followed by a lost response.
                }
                let response = if i == 4 {
                    assert!(first.starts_with(&format!("GET /api/v1/sessions/session-1/requests/{request_id} ")));
                    json!({"sessionId":"session-1","requestId":request_id,"state":"terminal","turn":{"status":"completed"}})
                } else { assert!(first.starts_with("GET /api/v1/hosts/local ")); json!({"hostId":"machine-1"}) };
                let bytes = serde_json::to_vec(&response).unwrap();
                write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).unwrap();
                reader.get_mut().write_all(&bytes).unwrap();
            }
            posts
        });
        let node = LocalNode { options: HashMap::from([("--base-url".into(),format!("http://{addr}")), ("--owner-token-file".into(),token.to_string_lossy().to_string())]) };
        assert!(validate_pending_size("machine-1", "session-1", &"\\".repeat(16384), "live").is_err());
        assert!(validate_pending_size("machine-1", "session-1", "small message", "live").is_ok());
        let oversized = node.send_once("machine-1", "session-1", &"\\".repeat(16384), "live").unwrap_err();
        assert!(!oversized.0 && oversized.1.contains("too large"));
        assert!(node.pending().unwrap().is_none());
        assert!(node.send_once("machine-1", "session-1", "test prompt", "live").unwrap_err().0);
        let pending = node.pending().unwrap().unwrap();
        assert_eq!(pending["sessionId"], "session-1");
        assert_eq!(pending["text"], "test prompt");
        assert!(node.forget_pending(&["machine-1".into(), "session-1".into(), "different-id".into(), "live".into()]).is_err());
        assert!(node.pending().unwrap().is_some());
        assert_eq!(node.pending_receipt("machine-1").unwrap()["receipt"]["state"], "terminal");
        assert!(node.pending().unwrap().is_none());
        assert_eq!(server.join().unwrap(), 1);
    }
    #[test]
    fn native_queue_lost_response_checks_queue_receipt_and_never_uses_live() {
        use std::{io::{BufRead, BufReader}, net::TcpListener, thread};
        let dir = tempfile::tempdir().unwrap();
        let private = dir.path().join("node");
        pharos_platform::create_private_dir(&private).unwrap();
        let token = private.join("owner-token");
        pharos_platform::create_private_file(&token).unwrap().write_all(b"test-only-token").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let mut request_id = String::new();
            let mut posts = 0;
            for i in 0..7 {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut first = String::new(); reader.read_line(&mut first).unwrap();
                let mut length = 0;
                loop { let mut line = String::new(); reader.read_line(&mut line).unwrap(); if line == "\r\n" { break; } if let Some((name, value)) = line.split_once(':') { if name.eq_ignore_ascii_case("content-length") { length = value.trim().parse::<usize>().unwrap(); } } }
                let mut body = vec![0; length]; reader.read_exact(&mut body).unwrap();
                if i == 1 {
                    assert!(first.starts_with("POST /api/v1/sessions/session-1/queue/native "));
                    let value: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(value["text"], "test prompt");
                    request_id = value["requestId"].as_str().unwrap().to_string(); posts += 1;
                    continue; // Simulate commit followed by a lost response.
                }
                if i == 4 {
                    assert!(first.starts_with(&format!("GET /api/v1/sessions/session-1/queue/native/requests/{request_id} ")));
                    write!(reader.get_mut(), "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                    continue;
                }
                let response = if i == 6 {
                    assert!(first.starts_with(&format!("GET /api/v1/sessions/session-1/queue/native/requests/{request_id} ")));
                    json!({"sessionId":"session-1","requestId":request_id,"state":"queued","submissionId":"submission-1"})
                } else { assert!(first.starts_with("GET /api/v1/hosts/local ")); json!({"hostId":"machine-1"}) };
                let bytes = serde_json::to_vec(&response).unwrap();
                write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).unwrap();
                reader.get_mut().write_all(&bytes).unwrap();
            }
            posts
        });
        let node = LocalNode { options: HashMap::from([("--base-url".into(),format!("http://{addr}")), ("--owner-token-file".into(),token.to_string_lossy().to_string())]) };
        assert!(validate_pending_size("machine-1", "session-1", &"\\".repeat(16384), "nativeQueue").is_err());
        assert!(validate_pending_size("machine-1", "session-1", "small message", "nativeQueue").is_ok());
        let oversized = node.send_once("machine-1", "session-1", &"\\".repeat(16384), "nativeQueue").unwrap_err();
        assert!(!oversized.0 && oversized.1.contains("too large"));
        assert!(node.pending().unwrap().is_none());
        assert!(node.send_once("machine-1", "session-1", "test prompt", "nativeQueue").unwrap_err().0);
        let pending = node.pending().unwrap().unwrap();
        assert_eq!(pending["sessionId"], "session-1");
        assert_eq!(pending["text"], "test prompt");
        assert!(node.forget_pending(&["machine-1".into(), "session-1".into(), "different-id".into(), "nativeQueue".into()]).is_err());
        assert!(node.pending().unwrap().is_some());
        assert_eq!(node.pending_receipt("machine-1").unwrap()["receipt"]["state"], "unknown");
        assert!(node.pending().unwrap().is_some());
        assert_eq!(node.pending_receipt("machine-1").unwrap()["receipt"]["state"], "queued");
        assert!(node.pending().unwrap().is_none());
        assert_eq!(server.join().unwrap(), 1);
    }
    #[test]
    fn hides_archived_and_sorts_real_instants() {
        let row = |id: &str, when: &str, archived: bool| json!({"sessionId":id,"title":id,"workspacePath":"/work","agentType":"codex","updatedAt":when,"archived":archived});
        let result=parse_rows(&json!({"sessions":[row("older","2026-01-01T10:00:00Z",false),row("newer","2026-01-01T12:00:00+01:00",false),row("hidden","2027-01-01T00:00:00Z",true)]})).unwrap();
        assert_eq!(
            result.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["newer", "older"]
        );
        let missing = json!({"sessions":[{"sessionId":"unknown","title":"unknown","workspacePath":"/work","agentType":"codex"}]});
        assert_eq!(parse_rows(&missing).unwrap()[0].updated_at, "");
    }
}
