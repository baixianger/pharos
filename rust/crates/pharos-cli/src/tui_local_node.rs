//! Read-only local Node access for the Session view. Reuses the owner CLI transport.
use serde_json::{Value, json};
use std::{collections::HashMap, path::PathBuf};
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
    fn get(&self, parts: &[&str]) -> Result<Value, String> {
        let path = parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        crate::owner_api::request("GET", &path, json!({}), &self.options).map_err(|(_, e)| e)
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
        self.get(&["sessions", id, "history"])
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
