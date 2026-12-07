//! Owner-local, read-only Codex history. Never resumes or starts a turn.
use pharos_api::{CanonicalTurn, ToolCallStatus, TurnPart, TurnStatus};
use pharos_codex_adapter::{AppServerTransport, StdioAppServer};
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn page(
    source: &Path,
    native_id: &str,
    session_id: &str,
    cursor: Option<&str>,
    limit: usize,
) -> Result<(Vec<CanonicalTurn>, Option<String>), &'static str> {
    let home = std::env::var_os("PHAROS_CODEX_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".codex")))
        .ok_or("Codex home unavailable")?;
    let home = home.canonicalize().map_err(|_| "Codex home unavailable")?;
    let source = source
        .canonicalize()
        .map_err(|_| "Codex history source unavailable")?;
    if !(source.starts_with(home.join("sessions"))
        || source.starts_with(home.join("archived_sessions")))
    {
        return Err("Codex history source belongs to a different home");
    }
    let executable = pharos_codex_adapter::resolve::resolve_codex_executable()
        .map_err(|_| "Codex unavailable")?;
    let extra = [("CODEX_HOME".to_owned(), home.to_string_lossy().into_owned())];
    let mut transport = StdioAppServer::connect_with_env(&executable, Some(&extra))
        .map_err(|_| "Codex history unavailable")?;
    let result = read_page(
        &mut transport,
        &source,
        native_id,
        session_id,
        cursor,
        limit,
    );
    transport.close();
    result
}

// Only information exposed by the vendor's persisted ThreadItem is projected.
// This is read-only and never creates a writer or executes a provider tool.
fn string_value(value: Option<&Value>) -> Option<String> {
    value.filter(|v| !v.is_null()).map(|v| {
        let text = v
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string());
        if text.len() <= 65536 {
            return text;
        }
        let end = text.floor_char_boundary(65500);
        format!("{}\n[truncated]", &text[..end])
    })
}
fn status(value: Option<&str>) -> Option<ToolCallStatus> {
    match value {
        Some("inProgress") => Some(ToolCallStatus::Running),
        Some("completed") => Some(ToolCallStatus::Completed),
        Some("failed" | "declined") => Some(ToolCallStatus::Failed),
        Some("interrupted") => Some(ToolCallStatus::Interrupted),
        _ => None,
    }
}
fn joined(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}
fn projected_item(item: &Value) -> Option<TurnPart> {
    let kind = item.get("type")?.as_str()?;
    if kind == "reasoning" {
        let text = joined(item.get("content"));
        let summary = joined(item.get("summary"));
        if text.is_empty() && summary.is_empty() {
            return None;
        }
        return Some(TurnPart::Reasoning {
            text,
            summary: (!summary.is_empty()).then_some(summary),
        });
    }
    // These event types have no status field. Keep their observed content as
    // plain timeline entries instead of inventing a tool success state.
    let event = match kind {
        "webSearch" => Some(("Web search", "query")),
        "imageView" => Some(("Image", "path")),
        "sleep" => Some(("Wait", "durationMs")),
        "subAgentActivity" => Some(("Subagent", "kind")),
        "contextCompaction" => Some(("Context compacted", "")),
        _ => None,
    };
    if let Some((label, key)) = event {
        let detail = string_value(item.get(key)).filter(|s| !s.is_empty());
        return Some(TurnPart::Text {
            text: detail.map_or_else(|| label.to_owned(), |d| format!("{label}: {d}")),
        });
    }
    let id = item.get("id")?.as_str()?.to_owned();
    let state = status(item.get("status").and_then(Value::as_str))?;
    let (name, input, output, diff, error) = match kind {
        "commandExecution" => (
            "bash".to_owned(),
            string_value(item.get("command")),
            string_value(item.get("aggregatedOutput")),
            None,
            None,
        ),
        "fileChange" => {
            let changes = item.get("changes").and_then(Value::as_array);
            let diff = changes.and_then(|values| {
                (values.len() == 1)
                    .then(|| string_value(values[0].get("diff")))
                    .flatten()
            });
            (
                "apply_patch".to_owned(),
                string_value(item.get("changes")),
                None,
                diff,
                None,
            )
        }
        "mcpToolCall" => (
            item.get("tool")?.as_str()?.to_owned(),
            string_value(item.get("arguments")),
            string_value(item.get("result")),
            None,
            string_value(item.get("error")),
        ),
        "dynamicToolCall" => (
            item.get("tool")?.as_str()?.to_owned(),
            string_value(item.get("arguments")),
            string_value(item.get("contentItems")),
            None,
            None,
        ),
        "collabAgentToolCall" => (
            item.get("tool")?.as_str()?.to_owned(),
            string_value(item.get("prompt")),
            string_value(item.get("agentsStates")),
            None,
            None,
        ),
        _ => return None,
    };
    Some(TurnPart::ToolCall {
        call_id: id,
        name,
        status: state,
        input,
        output,
        exit_code: item.get("exitCode").and_then(Value::as_i64),
        diff,
        error,
        meta: None,
    })
}

fn read_page(
    transport: &mut dyn AppServerTransport,
    source: &Path,
    native_id: &str,
    session_id: &str,
    cursor: Option<&str>,
    limit: usize,
) -> Result<(Vec<CanonicalTurn>, Option<String>), &'static str> {
    let metadata = transport
        .request(
            json!("history-read"),
            "thread/read",
            json!({"threadId":native_id,"includeTurns":false}),
        )
        .map_err(|_| "Codex thread metadata unavailable")?;
    let thread = metadata
        .get("thread")
        .ok_or("Codex thread metadata unavailable")?;
    if thread.get("id").and_then(Value::as_str) != Some(native_id) {
        return Err("Codex thread identity mismatch");
    }
    let returned_path = thread
        .get("path")
        .and_then(Value::as_str)
        .ok_or("Codex history source unverified")?;
    if Path::new(returned_path).canonicalize().ok().as_deref() != Some(source) {
        return Err("Codex history source mismatch");
    }
    let result = transport.request(json!("history-page"), "thread/turns/list", json!({"threadId":native_id,"cursor":cursor,"limit":limit,"sortDirection":"desc","itemsView":"full"}))
        .map_err(|_| "Codex history page unavailable")?;
    let data = result
        .get("data")
        .and_then(Value::as_array)
        .ok_or("invalid Codex history page")?;
    if data.len() > limit {
        return Err("invalid Codex history page");
    }
    let next = match result.get("nextCursor") {
        Some(Value::Null) => None,
        Some(Value::String(s)) if !s.is_empty() && s.len() <= 4000 => Some(s.clone()),
        _ => return Err("invalid Codex history cursor"),
    };
    let mut turns = Vec::with_capacity(data.len());
    for item in data {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .ok_or("invalid Codex turn")?;
        let status = match item.get("status").and_then(Value::as_str) {
            Some("completed") => TurnStatus::Completed,
            Some("failed") => TurnStatus::Failed,
            Some("interrupted") => TurnStatus::Cancelled,
            Some("inProgress") => TurnStatus::InProgress,
            _ => TurnStatus::Unknown,
        };
        let mut parts = Vec::new();
        for entry in item
            .get("items")
            .and_then(Value::as_array)
            .ok_or("Codex history items unavailable")?
        {
            match entry.get("type").and_then(Value::as_str) {
                Some("userMessage") => {
                    for content in entry
                        .get("content")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if content.get("type").and_then(Value::as_str) == Some("text") {
                            if let Some(text) = content.get("text").and_then(Value::as_str) {
                                parts.push(TurnPart::UserText { text: text.into() });
                            }
                        }
                    }
                }
                Some("agentMessage") => {
                    if let Some(text) = entry.get("text").and_then(Value::as_str) {
                        parts.push(TurnPart::Text { text: text.into() });
                    }
                }
                _ => {
                    if let Some(part) = projected_item(entry) {
                        parts.push(part);
                    }
                }
            }
        }
        // Codex turn pages do not guarantee timestamps or a global turn index.
        turns.push(CanonicalTurn {
            turn_id: id.into(),
            session_id: session_id.into(),
            turn_number: 0,
            status,
            created_at: String::new(),
            completed_at: None,
            assistant_text: vec![],
            parts,
        });
    }
    turns.reverse();
    Ok((turns, next))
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
        let (turns, next) = read_page(&mut rpc, &path, "native", "owner-id", None, 10).unwrap();
        assert_eq!(next.as_deref(), Some("older"));
        assert_eq!(turns[0].session_id, "owner-id");
        assert_eq!(turns[0].parts.len(), 2);
        assert_eq!(rpc.methods(), ["thread/read", "thread/turns/list"]);
        let mut wrong = RecordedAppServer::new().respond(
            "thread/read",
            json!({"thread":{"id":"native","path":"/wrong"}}),
        );
        assert!(read_page(&mut wrong, &path, "native", "owner-id", None, 10).is_err());
        assert_eq!(wrong.methods(), ["thread/read"]);
    }

    #[test]
    fn preserves_real_item_order_and_status_without_guessing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        std::fs::write(&path, "").unwrap();
        let path = path.canonicalize().unwrap();
        let mut rpc = RecordedAppServer::new()
            .respond("thread/read", json!({"thread":{"id":"native","path":path}}))
            .respond("thread/turns/list", json!({"data":[{"id":"turn","status":"completed","items":[
                {"type":"userMessage","content":[{"type":"text","text":"hi"}]},
                {"type":"reasoning","id":"r","content":["thought"],"summary":["summary"]},
                {"type":"commandExecution","id":"c","status":"completed","command":"pwd","aggregatedOutput":"/tmp","exitCode":0},
                {"type":"dynamicToolCall","id":"d","tool":"custom","status":"failed","arguments":{"key":"value"},"contentItems":[{"type":"inputText","text":"failed"}]},
                {"type":"fileChange","id":"f","status":"completed","changes":[{"path":"a","diff":"+line"}]},
                {"type":"commandExecution","id":"unknown","command":"no status"},
                {"type":"agentMessage","text":"done"}]}],"nextCursor":null}));
        let (turns, _) = read_page(&mut rpc, &path, "native", "session", None, 10).unwrap();
        let parts = &turns[0].parts;
        assert_eq!(parts.len(), 6);
        assert!(
            matches!(&parts[1], TurnPart::Reasoning { text, summary } if text == "thought" && summary.as_deref() == Some("summary"))
        );
        assert!(
            matches!(&parts[2], TurnPart::ToolCall { call_id, status: ToolCallStatus::Completed, input: Some(input), output: Some(output), exit_code: Some(0), .. } if call_id == "c" && input == "pwd" && output == "/tmp")
        );
        assert!(
            matches!(&parts[3], TurnPart::ToolCall { call_id, status: ToolCallStatus::Failed, output: Some(output), .. } if call_id == "d" && output.contains("failed"))
        );
        assert!(
            matches!(&parts[4], TurnPart::ToolCall { diff: Some(diff), .. } if diff == "+line")
        );
        assert!(matches!(&parts[5], TurnPart::Text { text } if text == "done"));
        assert_eq!(rpc.methods(), ["thread/read", "thread/turns/list"]);
    }

    #[test]
    fn statusless_history_events_do_not_claim_success() {
        assert!(
            matches!(projected_item(&json!({"type":"webSearch","query":"example"})), Some(TurnPart::Text { text }) if text == "Web search: example")
        );
        assert!(
            matches!(projected_item(&json!({"type":"contextCompaction"})), Some(TurnPart::Text { text }) if text == "Context compacted")
        );
        assert!(
            projected_item(&json!({"type":"commandExecution","id":"x","command":"pwd"})).is_none()
        );
        let huge = "猫".repeat(30000);
        let bounded = string_value(Some(&json!(huge))).unwrap();
        assert!(bounded.len() <= 65536 && bounded.ends_with("[truncated]"));
    }

    #[test]
    #[ignore = "explicit real Codex read-only probe; requires an existing thread and source"]
    fn real_codex_history_page_read_only() {
        let id = std::env::var("PHAROS_HISTORY_TEST_ID").unwrap();
        let path = std::env::var("PHAROS_HISTORY_TEST_SOURCE").unwrap();
        let (first, cursor) =
            page(Path::new(&path), &id, "fixture-owner-session", None, 30).unwrap();
        assert!(!first.is_empty());
        let tools = first
            .iter()
            .flat_map(|t| &t.parts)
            .filter(|p| matches!(p, TurnPart::ToolCall { .. }))
            .count();
        let reasoning = first
            .iter()
            .flat_map(|t| &t.parts)
            .filter(|p| matches!(p, TurnPart::Reasoning { .. }))
            .count();
        eprintln!(
            "read-only history: turns={} tool_calls={} reasoning={}",
            first.len(),
            tools,
            reasoning
        );
        assert!(tools > 0, "expected real tool parts");
        let executable = pharos_codex_adapter::resolve::resolve_codex_executable().unwrap();
        let mut rpc = StdioAppServer::connect_with_env(&executable, None).unwrap();
        let response = rpc.request(json!("inspect"), "thread/turns/list", json!({"threadId":id,"cursor":null,"limit":30,"sortDirection":"desc","itemsView":"full"})).unwrap();
        let mut items = 0usize;
        let mut content = 0usize;
        let mut summaries = 0usize;
        for turn in response["data"].as_array().unwrap() {
            for item in turn["items"].as_array().unwrap() {
                if item["type"] == "reasoning" {
                    items += 1;
                    content += usize::from(!joined(item.get("content")).is_empty());
                    summaries += usize::from(!joined(item.get("summary")).is_empty());
                }
            }
        }
        rpc.close();
        eprintln!(
            "read-only reasoning fields: items={items} nonempty_content={content} nonempty_summary={summaries}"
        );
        if let Some(cursor) = cursor {
            let (second, _) = page(
                Path::new(&path),
                &id,
                "fixture-owner-session",
                Some(&cursor),
                3,
            )
            .unwrap();
            assert!(!second.is_empty());
            assert!(
                first
                    .iter()
                    .all(|a| second.iter().all(|b| a.turn_id != b.turn_id))
            );
        }
    }
}
