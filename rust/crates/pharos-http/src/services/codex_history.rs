//! Owner-local, read-only Codex history. Never resumes or starts a turn.
use std::path::Path;
use pharos_api::{CanonicalTurn, TurnPart, TurnStatus};
use pharos_codex_adapter::{AppServerTransport, StdioAppServer};
use serde_json::{json, Value};

pub(super) fn page(source: &Path, native_id: &str, session_id: &str, cursor: Option<&str>, limit: usize) -> Result<(Vec<CanonicalTurn>, Option<String>), &'static str> {
    let home = std::env::var_os("PHAROS_CODEX_HOME").map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".codex")))
        .ok_or("Codex home unavailable")?;
    let home = home.canonicalize().map_err(|_| "Codex home unavailable")?;
    let source = source.canonicalize().map_err(|_| "Codex history source unavailable")?;
    if !(source.starts_with(home.join("sessions")) || source.starts_with(home.join("archived_sessions"))) {
        return Err("Codex history source belongs to a different home");
    }
    let executable = pharos_codex_adapter::resolve::resolve_codex_executable().map_err(|_| "Codex unavailable")?;
    let extra = [("CODEX_HOME".to_owned(), home.to_string_lossy().into_owned())];
    let mut transport = StdioAppServer::connect_with_env(&executable, Some(&extra)).map_err(|_| "Codex history unavailable")?;
    let result = read_page(&mut transport, &source, native_id, session_id, cursor, limit);
    transport.close();
    result
}

fn read_page(transport: &mut dyn AppServerTransport, source: &Path, native_id: &str, session_id: &str, cursor: Option<&str>, limit: usize) -> Result<(Vec<CanonicalTurn>, Option<String>), &'static str> {
    let metadata = transport.request(json!("history-read"), "thread/read", json!({"threadId":native_id,"includeTurns":false}))
        .map_err(|_| "Codex thread metadata unavailable")?;
    let thread = metadata.get("thread").ok_or("Codex thread metadata unavailable")?;
    if thread.get("id").and_then(Value::as_str) != Some(native_id) { return Err("Codex thread identity mismatch"); }
    let returned_path = thread.get("path").and_then(Value::as_str).ok_or("Codex history source unverified")?;
    if Path::new(returned_path).canonicalize().ok().as_deref() != Some(source) { return Err("Codex history source mismatch"); }
    let result = transport.request(json!("history-page"), "thread/turns/list", json!({"threadId":native_id,"cursor":cursor,"limit":limit,"sortDirection":"desc","itemsView":"full"}))
        .map_err(|_| "Codex history page unavailable")?;
    let data = result.get("data").and_then(Value::as_array).ok_or("invalid Codex history page")?;
    if data.len() > limit { return Err("invalid Codex history page"); }
    let next = match result.get("nextCursor") { Some(Value::Null) => None, Some(Value::String(s)) if !s.is_empty() && s.len() <= 4000 => Some(s.clone()), _ => return Err("invalid Codex history cursor") };
    let mut turns = Vec::with_capacity(data.len());
    for item in data {
        let id = item.get("id").and_then(Value::as_str).ok_or("invalid Codex turn")?;
        let status = match item.get("status").and_then(Value::as_str) {
            Some("completed") => TurnStatus::Completed, Some("failed") => TurnStatus::Failed,
            Some("interrupted") => TurnStatus::Cancelled, Some("inProgress") => TurnStatus::InProgress, _ => TurnStatus::Unknown,
        };
        let mut parts = Vec::new();
        for entry in item.get("items").and_then(Value::as_array).ok_or("Codex history items unavailable")? {
            match entry.get("type").and_then(Value::as_str) {
                Some("userMessage") => for content in entry.get("content").and_then(Value::as_array).into_iter().flatten() {
                    if content.get("type").and_then(Value::as_str) == Some("text") {
                        if let Some(text) = content.get("text").and_then(Value::as_str) { parts.push(TurnPart::UserText { text: text.into() }); }
                    }
                },
                Some("agentMessage") => if let Some(text) = entry.get("text").and_then(Value::as_str) { parts.push(TurnPart::Text { text: text.into() }); },
                _ => {}
            }
        }
        // Codex turn pages do not guarantee timestamps or a global turn index.
        turns.push(CanonicalTurn {turn_id:id.into(),session_id:session_id.into(),turn_number:0,status,created_at:String::new(),completed_at:None,assistant_text:vec![],parts});
    }
    turns.reverse();
    Ok((turns,next))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_codex_adapter::RecordedAppServer;
    #[test]
    fn verifies_source_and_reads_page_without_resuming() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        std::fs::write(&path, "").unwrap();
        let path = path.canonicalize().unwrap();
        let mut rpc = RecordedAppServer::new()
            .respond("thread/read", json!({"thread":{"id":"native","path":path}}))
            .respond("thread/turns/list", json!({"data":[{"id":"new","status":"completed","items":[{"type":"userMessage","content":[{"type":"text","text":"hello"}]},{"type":"agentMessage","text":"answer"}]}],"nextCursor":"older"}));
        let (turns,next) = read_page(&mut rpc, &path, "native", "owner-id", None, 10).unwrap();
        assert_eq!(next.as_deref(), Some("older"));
        assert_eq!(turns[0].session_id, "owner-id");
        assert_eq!(turns[0].parts.len(), 2);
        assert_eq!(rpc.methods(), ["thread/read", "thread/turns/list"]);
        let mut wrong = RecordedAppServer::new().respond("thread/read", json!({"thread":{"id":"native","path":"/wrong"}}));
        assert!(read_page(&mut wrong, &path, "native", "owner-id", None, 10).is_err());
        assert_eq!(wrong.methods(), ["thread/read"]);
    }

    #[test]
    #[ignore = "explicit real Codex read-only probe; requires an existing thread and source"]
    fn real_codex_history_page_read_only() {
        let id = std::env::var("PHAROS_HISTORY_TEST_ID").unwrap();
        let path = std::env::var("PHAROS_HISTORY_TEST_SOURCE").unwrap();
        let (first, cursor) = page(Path::new(&path), &id, "fixture-owner-session", None, 3).unwrap();
        assert!(!first.is_empty());
        if let Some(cursor) = cursor {
            let (second, _) = page(Path::new(&path), &id, "fixture-owner-session", Some(&cursor), 3).unwrap();
            assert!(!second.is_empty());
            assert!(first.iter().all(|a| second.iter().all(|b| a.turn_id != b.turn_id)));
        }
    }
}
