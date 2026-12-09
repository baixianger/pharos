//! Server access for the TUI. Credentials stay in the session file.
use serde_json::{Value, json};
use std::{io::Read, path::PathBuf, time::{Duration, Instant}};
use url::Url;

pub(crate) struct RemoteClient {
    base: Url,
    origin: Url,
    session_file: PathBuf,
    tenant: String,
    agent: ureq::Agent,
}

fn segment(value: &str) -> Result<&str, String> {
    if value.is_empty()
        || value.len() > 128
        || matches!(value, "." | "..")
        || value
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
    {
        return Err("Invalid remote identifier".into());
    }
    Ok(value)
}

impl RemoteClient {
    pub(crate) fn new(
        base: Url,
        origin: Url,
        session_file: PathBuf,
        tenant: String,
    ) -> Result<Self, String> {
        let base = crate::tenant_commands::validated_url(base.as_str(), false)?;
        let origin = crate::tenant_commands::validated_url(origin.as_str(), true)?;
        if !session_file.is_absolute() {
            return Err("Session file must be absolute".into());
        }
        segment(&tenant)?;
        // Validate provenance now, then re-read for each operation so logout is respected.
        drop(crate::tenant_commands::read_session(
            &session_file,
            &base,
            &origin,
        )?);
        Ok(Self {
            base,
            origin,
            session_file,
            tenant,
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(30))
                .build(),
        })
    }
    /// Operations whose outcome is unknown must stay recoverable after a
    /// restart, so the idempotency key is written beside the session file
    /// before the POST and removed only when a receipt settles it.
    fn journal_path(&self) -> PathBuf {
        self.session_file.with_extension("operations.json")
    }
    fn journal_record(&self, node: &str, kind: &str, key: &str) -> Result<(), String> {
        use std::io::Write;
        let path = self.journal_path();
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path).map_err(|_| "Cannot write operation journal".to_string())?;
        let line = json!({"node": node, "kind": kind, "key": key});
        writeln!(file, "{line}").map_err(|_| "Cannot write operation journal".to_string())?;
        file.sync_all().map_err(|_| "Cannot write operation journal".to_string())
    }
    fn journal_release(&self, key: &str) {
        let path = self.journal_path();
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let remaining: Vec<&str> = text
            .lines()
            .filter(|line| !line.contains(&format!("\"{key}\"")))
            .collect();
        if remaining.len() == text.lines().count() {
            return;
        }
        if remaining.is_empty() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        let mut body = remaining.join("\n");
        body.push('\n');
        if std::fs::write(&path, body).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }

    fn get(&self, tail: &[&str], query: &[(&str, &str)]) -> Result<Value, String> {
        let mut path = vec!["api", "v1", "tenants", &self.tenant];
        path.extend_from_slice(tail);
        let mut url = crate::tenant_commands::endpoint(&self.base, &path)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query.iter().copied());
        }
        let session =
            crate::tenant_commands::read_session(&self.session_file, &self.base, &self.origin)?;
        let response = crate::tenant_commands::request(
            &self.agent,
            "GET",
            url,
            &self.origin,
            Some(&session),
            None,
            None,
        )?;
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(8 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read Server response")?;
        if bytes.len() > 8 * 1024 * 1024 {
            return Err("Server response too large".into());
        }
        serde_json::from_slice(&bytes).map_err(|_| "Invalid Server response".into())
    }
    pub(crate) fn list_nodes(&self) -> Result<Vec<(String, String)>, String> {
        let response = self.get(&["nodes"], &[])?;
        let rows = response
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or("Invalid Server Node list")?;
        rows.iter()
            .map(|row| {
                let id = row
                    .get("nodeId")
                    .and_then(Value::as_str)
                    .ok_or("Invalid Server Node")?;
                segment(id)?;
                let name = row
                    .get("displayName")
                    .and_then(Value::as_str)
                    .ok_or("Invalid Server Node")?;
                Ok((id.into(), name.into()))
            })
            .collect()
    }
    pub(crate) fn inventory_page(&self, node: &str, cursor: Option<&str>) -> Result<Value, String> {
        segment(node)?;
        if cursor.is_some_and(|c| c.is_empty() || c.len() > 256 || c.chars().any(char::is_control))
        {
            return Err("Invalid inventory cursor".into());
        }
        let mut query = vec![("archived", "hide"), ("limit", "100")];
        if let Some(cursor) = cursor {
            query.push(("cursor", cursor));
        }
        match self.get(&["nodes", node, "inventory"], &query) {
            Ok(value) => Ok(value),
            // A Server older than the client's pagination contract accepts only
            // `cursor`. Retry the minimal request instead of failing the whole
            // remote view; the response keeps the same session shape.
            Err(error) if error == "HTTP 400" => {
                let minimal: Vec<(&str, &str)> = cursor
                    .map(|cursor| vec![("cursor", cursor)])
                    .unwrap_or_default();
                self.get(&["nodes", node, "inventory"], &minimal)
                    .map_err(|error| {
                        if error == "HTTP 409" {
                            "Inventory changed or expired; refresh the list (HTTP 409)".into()
                        } else {
                            error
                        }
                    })
            }
            Err(error) => Err(if error == "HTTP 409" {
                "Inventory changed or expired; refresh the list (HTTP 409)".into()
            } else {
                error
            }),
        }
    }
    pub(crate) fn usage(&self, node: &str, refresh: bool) -> Result<Value, String> {
        segment(node)?;
        // The Server exposes only its mirrored usage snapshot. A manual refresh
        // re-reads that snapshot instead of failing; an error here would clear
        // the values already on screen.
        let _ = refresh;
        self.get(&["nodes", node, "usage"], &[])
    }
    pub(crate) fn delivery_options(&self, node: &str, session: &str) -> Result<Value, String> {
        segment(node)?;
        segment(session)?;
        self.get(&["nodes", node, "sessions", session, "delivery-options"], &[])
    }
    pub(crate) fn progress(&self, node: &str, session: &str) -> Result<Value, String> {
        segment(node)?;
        segment(session)?;
        self.get(&["nodes", node, "sessions", session, "progress"], &[])
    }
    pub(crate) fn history(&self, node: &str, session: &str) -> Result<Value, String> {
        self.history_page(node, session, None)
    }
    /// One page of a remote transcript. The full `/history` response is bounded
    /// by the Node stream frame budget, so long Sessions must be walked by page.
    pub(crate) fn history_page(
        &self,
        node: &str,
        session: &str,
        cursor: Option<&str>,
    ) -> Result<Value, String> {
        segment(node)?;
        segment(session)?;
        if cursor.is_some_and(|c| c.is_empty() || c.len() > 512 || c.chars().any(char::is_control)) {
            return Err("Invalid history cursor".into());
        }
        let mut query = vec![("limit", "30")];
        if let Some(cursor) = cursor {
            query.push(("cursor", cursor));
        }
        self.get(&["nodes", node, "sessions", session, "history-page"], &query)
            .map_err(|e| {
                if e == "HTTP 501" {
                    "History unsupported by this Node (HTTP 501)".into()
                } else {
                    e
                }
            })
    }

    pub(crate) fn capabilities(&self, node: &str) -> Result<Value, String> {
        segment(node)?;
        self.get(&["nodes", node, "capabilities"], &[])
    }

    /// Send one message to a remote Session. The Server relays it to the owning
    /// Node; a repeated request id must not be submitted again by the caller.
    pub(crate) fn send(
        &self,
        node: &str,
        session: &str,
        text: &str,
        request_id: &str,
    ) -> Result<Value, String> {
        segment(node)?;
        segment(session)?;
        if request_id.is_empty()
            || request_id.len() > 128
            || request_id.chars().any(char::is_control)
        {
            return Err("Invalid request ID".into());
        }
        let url = crate::tenant_commands::endpoint(
            &self.base,
            &[
                "api",
                "v1",
                "tenants",
                &self.tenant,
                "nodes",
                node,
                "sessions",
                session,
                "messages",
            ],
        )?;
        // A stopped adapter needs a delivery mode: ask the Node which one is
        // possible so a dormant Session is revived instead of refused.
        let delivery = self
            .get(&["nodes", node, "sessions", session, "delivery-options"], &[])
            .ok()
            .and_then(|value| value.get("mode").and_then(Value::as_str).map(str::to_owned))
            .filter(|mode| mode == "dormant" || mode == "nativeQueue");
        let session =
            crate::tenant_commands::read_session(&self.session_file, &self.base, &self.origin)?;
        let mut body = json!({"text": text, "requestId": request_id});
        if let Some(delivery) = delivery {
            body["delivery"] = Value::String(delivery);
        }
        let response = crate::tenant_commands::request(
            &self.agent,
            "POST",
            url,
            &self.origin,
            Some(&session),
            Some(body),
            Some(request_id),
        )?;
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(8 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read Server response")?;
        serde_json::from_slice(&bytes).map_err(|_| "Invalid Server response".into())
    }

    /// Submit once, then use only the durable receipt endpoint. A timeout,
    /// lost response, or malformed receipt cannot justify another POST.
    fn operation(&self, node: &str, kind: &str, body: Value, unknown: &str) -> Result<Value, String> {
        segment(node)?;
        let key = uuid::Uuid::new_v4().to_string();
        let mut path = vec!["api", "v1", "tenants", &self.tenant, "nodes", node];
        match kind {
            "browse" => path.extend_from_slice(&["fs", "list"]),
            "session" => path.push("sessions"),
            _ => return Err("Invalid operation".into()),
        }
        let url = crate::tenant_commands::endpoint(&self.base, &path)?;
        self.journal_record(node, kind, &key)?;
        let session = crate::tenant_commands::read_session(&self.session_file, &self.base, &self.origin)?;
        let response = crate::tenant_commands::request(&self.agent, "POST", url, &self.origin, Some(&session), Some(body), Some(&key));
        // Even a lost POST response can be recovered by looking up its key.
        // Do not infer completion from HTTP 202 or retry the mutation.
        let mut view = match response {
            Ok(response) => {
                let mut bytes = Vec::new();
                if response.into_reader().take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes).is_err()
                    || bytes.len() > 8 * 1024 * 1024 { None }
                else { serde_json::from_slice::<Value>(&bytes).ok() }
            }
            Err(_) => None,
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(value) = view.take() {
                if value.get("operationId").and_then(Value::as_str) != Some(key.as_str()) { return Err(unknown.into()); }
                match value.get("status").and_then(Value::as_str) {
                    Some("completed") => {
                        let receipt = value.get("receipt").ok_or(unknown)?;
                        if receipt.get("type").and_then(Value::as_str) != Some("operationReceipt")
                            || receipt.get("ok").and_then(Value::as_bool) != Some(true) { return Err(unknown.into()); }
                        let result = receipt.get("result").filter(|v| v.is_object()).cloned().ok_or_else(|| unknown.to_owned())?;
                        self.journal_release(&key);
                        return Ok(result);
                    }
                    Some("failed") => {
                        let receipt = value.get("receipt").ok_or(unknown)?;
                        if receipt.get("type").and_then(Value::as_str) != Some("operationReceipt")
                            || receipt.get("ok").and_then(Value::as_bool) != Some(false) { return Err(unknown.into()); }
                        self.journal_release(&key);
                        return Err("Node rejected the operation".into());
                    }
                    Some("outcomeUnknown") => return Err(format!("{unknown} (operation {key})")),
                    Some("pending") => {},
                    _ => return Err(unknown.into()),
                }
            }
            if Instant::now() >= deadline { return Err(format!("{unknown} (operation {key})")); }
            std::thread::sleep(Duration::from_millis(500));
            view = self.get(&["nodes", node, "operations", &key], &[]).ok();
        }
    }

    pub(crate) fn browse(&self, node: &str, path: &str) -> Result<Value, String> {
        if path.is_empty() || path.len() > 4096 || path.chars().any(char::is_control) { return Err("Invalid directory".into()); }
        let value = self.operation(node, "browse", serde_json::json!({"path":path}), "Directory request outcome unknown")?;
        if value.get("path").and_then(Value::as_str).is_none() || value.get("entries").and_then(Value::as_array).is_none() {
            return Err("Invalid directory response".into());
        }
        Ok(value)
    }

    pub(crate) fn create_session(&self, node: &str, request: &pharos_api::CreateSessionRequest) -> Result<Value, String> {
        const UNKNOWN: &str = "Session creation outcome unknown; check the original Node before retrying";
        let body = serde_json::to_value(request).map_err(|_| "Invalid session request")?;
        let value = self.operation(node, "session", body, UNKNOWN)?;
        let id = value.get("sessionId").and_then(Value::as_str).ok_or(UNKNOWN)?;
        segment(id).map_err(|_| UNKNOWN.to_owned())?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn operation_journal_keeps_unknown_keys_and_drops_settled_ones() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session");
        std::fs::write(&file, serde_json::json!({"base":"https://pharos.example/","origin":"https://pharos.example/","cookie":"x=y"}).to_string()).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let base = Url::parse("https://pharos.example/").unwrap();
        let client = RemoteClient::new(base.clone(), base, file.clone(), "tenant".into()).unwrap();
        client.journal_record("node", "session", "key-a").unwrap();
        client.journal_record("node", "session", "key-b").unwrap();
        let journal = file.with_extension("operations.json");
        let text = std::fs::read_to_string(&journal).unwrap();
        assert!(text.contains("key-a") && text.contains("key-b"));
        assert_eq!(std::fs::metadata(&journal).unwrap().permissions().mode() & 0o777, 0o600);
        client.journal_release("key-a");
        let text = std::fs::read_to_string(&journal).unwrap();
        assert!(!text.contains("key-a") && text.contains("key-b"));
        client.journal_release("key-b");
        assert!(!journal.exists());
    }

    #[cfg(unix)]
    #[test]
    fn durable_browse_posts_once_and_waits_for_receipt() {
        use std::{io::{Read, Write}, net::TcpListener, os::unix::fs::PermissionsExt, thread};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session");
        std::fs::write(&file, serde_json::json!({"base":base.as_str(),"origin":base.as_str(),"cookie":"test=private"}).to_string()).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let worker = thread::spawn(move || {
            let mut key = String::new();
            for index in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut input = Vec::new(); let mut chunk = [0; 4096];
                while !input.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = stream.read(&mut chunk).unwrap(); assert!(n > 0); input.extend_from_slice(&chunk[..n]);
                }
                let request = String::from_utf8_lossy(&input);
                let body = if index == 0 {
                    assert!(request.starts_with("POST ") && request.contains("/fs/list "));
                    key = request.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("idempotency-key").then(|| value.trim().to_owned())
                    }).unwrap();
                    serde_json::json!({"operationId":key,"status":"pending","receipt":null})
                } else {
                    assert!(request.starts_with("GET ") && request.contains(&format!("/operations/{key} ")));
                    serde_json::json!({"operationId":key,"status":"completed","receipt":{"type":"operationReceipt","operationId":"wire","ok":true,"result":{"path":"/tmp","entries":[],"truncated":false}}})
                }.to_string();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
            }
        });
        let client = RemoteClient::new(base.clone(), base, file, "tenant".into()).unwrap();
        let value = client.browse("node", "/tmp").unwrap();
        assert_eq!(value["path"], "/tmp");
        worker.join().unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn unknown_session_receipt_never_counts_as_success() {
        use std::{io::{Read, Write}, net::TcpListener, os::unix::fs::PermissionsExt, thread};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session");
        std::fs::write(&file, serde_json::json!({"base":base.as_str(),"origin":base.as_str(),"cookie":"test=private"}).to_string()).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut input = Vec::new(); let mut chunk = [0; 4096];
            while !input.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut chunk).unwrap(); assert!(n > 0); input.extend_from_slice(&chunk[..n]);
            }
            let request = String::from_utf8_lossy(&input);
            assert!(request.starts_with("POST ") && request.contains("/sessions "));
            let key = request.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("idempotency-key").then(|| value.trim().to_owned())
            }).unwrap();
            let body = serde_json::json!({"operationId":key,"status":"outcomeUnknown","receipt":null}).to_string();
            write!(stream, "HTTP/1.1 202 Accepted\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let client = RemoteClient::new(base.clone(), base, file, "tenant".into()).unwrap();
        let result = client.create_session("node", &pharos_api::CreateSessionRequest::default());
        let error = result.unwrap_err();
        assert!(error.starts_with("Session creation outcome unknown; check the original Node before retrying"));
        assert!(error.contains("(operation "), "an unknown outcome must name its recoverable operation: {error}");
        worker.join().unwrap();
    }
    #[test]
    fn identifiers_do_not_change_path_structure() {
        for id in ["", ".", "..", "a/b", "a\\b", "a\nb"] {
            assert!(segment(id).is_err());
        }
        assert!(segment("ed25519:abc").is_ok());
        assert!(segment("discovered:codex:local:abc").is_ok());
    }
    #[cfg(unix)]
    #[test]
    fn server_errors_keep_cursor_and_history_semantics() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            os::unix::fs::PermissionsExt,
            thread,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session");
        std::fs::write(&file,serde_json::json!({"base":base.as_str(),"origin":base.as_str(),"cookie":"test=private"}).to_string()).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let worker = thread::spawn(move || {
            for (status, path) in [
                ("409 Conflict", "cursor=x%26y"),
                ("501 Not Implemented", "history"),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut input = Vec::new();
                let mut chunk = [0; 4096];
                loop {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    input.extend_from_slice(&chunk[..n]);
                    if input.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                    assert!(input.len() < 16384);
                }
                let request = String::from_utf8_lossy(&input);
                assert!(request.contains(path));
                assert!(
                    request
                        .to_ascii_lowercase()
                        .contains("cookie: test=private")
                );
                assert!(
                    request
                        .to_ascii_lowercase()
                        .contains("origin: http://127.0.0.1:")
                );
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            }
        });
        let client = RemoteClient::new(base.clone(), base, file, "tenant-a".into()).unwrap();
        assert!(
            client
                .inventory_page("ed25519:abc", Some("x&y"))
                .unwrap_err()
                .contains("refresh")
        );
        assert!(
            client
                .history("ed25519:abc", "session")
                .unwrap_err()
                .contains("unsupported")
        );
        assert!(client.usage("ed25519:abc", true).is_err());
        worker.join().unwrap();
    }
    #[test]
    fn cursor_is_encoded_as_query_data() {
        let base = Url::parse("https://example.test/").unwrap();
        let mut url =
            crate::tenant_commands::endpoint(&base, &["api", "nodes", "ed25519:abc", "inventory"])
                .unwrap();
        url.query_pairs_mut().append_pair("cursor", "x&limit=1");
        assert_eq!(
            url.query_pairs().collect::<Vec<_>>(),
            vec![("cursor".into(), "x&limit=1".into())]
        );
    }
}
