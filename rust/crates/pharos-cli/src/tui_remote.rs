//! Read-only Server access for the TUI. Credentials stay in the session file.
use serde_json::Value;
use std::{io::Read, path::PathBuf, time::Duration};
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
        self.get(&["nodes", node, "inventory"], &query)
            .map_err(|e| {
                if e == "HTTP 409" {
                    "Inventory changed or expired; refresh the list (HTTP 409)".into()
                } else {
                    e
                }
            })
    }
    pub(crate) fn usage(&self, node: &str, refresh: bool) -> Result<Value, String> {
        segment(node)?;
        if refresh {
            return Err("Server does not support a usage refresh request".into());
        }
        self.get(&["nodes", node, "usage"], &[])
    }
    pub(crate) fn history(&self, node: &str, session: &str) -> Result<Value, String> {
        segment(node)?;
        segment(session)?;
        self.get(&["nodes", node, "sessions", session, "history"], &[])
            .map_err(|e| {
                if e == "HTTP 501" {
                    "History unsupported by this Node (HTTP 501)".into()
                } else {
                    e
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
