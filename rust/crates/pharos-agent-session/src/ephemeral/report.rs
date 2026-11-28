//! Structured report parse + validate (ADR-0019 §5).

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StructuredReport {
    pub conclusion: String,
    #[serde(default)]
    pub changes: Vec<String>,
    #[serde(default)]
    pub artifacts: Vec<String>,
    #[serde(default)]
    pub open_issues: Vec<String>,
}

impl StructuredReport {
    pub fn is_acceptable(&self) -> bool {
        !self.conclusion.trim().is_empty()
    }
}

/// Extract a report from assistant text (JSON object or fenced ```json block).
pub fn parse_structured_report(text: &str) -> Option<StructuredReport> {
    if let Some(report) = try_parse_json_object(text) {
        return Some(report).filter(|r| r.is_acceptable());
    }
    for block in extract_fenced_json_blocks(text) {
        if let Some(report) = try_parse_json_object(&block) {
            if report.is_acceptable() {
                return Some(report);
            }
        }
    }
    None
}

/// Walk stream-json / JSONL lines and parse report from concatenated assistant text.
pub fn parse_structured_report_from_stream_json(stdout: &str) -> Option<StructuredReport> {
    let mut assistant = String::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            assistant.push_str(trimmed);
            assistant.push('\n');
            continue;
        };
        push_assistant_fragments(&value, &mut assistant);
    }
    if assistant.trim().is_empty() {
        parse_structured_report(stdout)
    } else {
        parse_structured_report(&assistant).or_else(|| parse_structured_report(stdout))
    }
}

fn push_assistant_fragments(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            for key in [
                "text",
                "content",
                "message",
                "result",
                "delta",
                "assistant",
                "last_agent_message",
            ] {
                if let Some(Value::String(s)) = map.get(key) {
                    out.push_str(s);
                    out.push('\n');
                }
            }
            if let Some(Value::Object(msg)) = map.get("message") {
                if let Some(Value::String(s)) = msg.get("content") {
                    out.push_str(s);
                    out.push('\n');
                }
                if let Some(Value::Array(parts)) = msg.get("content") {
                    for part in parts {
                        if let Some(Value::String(s)) = part.get("text") {
                            out.push_str(s);
                            out.push('\n');
                        }
                    }
                }
            }
            if let Some(Value::Array(parts)) = map.get("content") {
                for part in parts {
                    if let Some(Value::String(s)) = part.get("text") {
                        out.push_str(s);
                        out.push('\n');
                    } else if let Value::String(s) = part {
                        out.push_str(s);
                        out.push('\n');
                    }
                }
            }
        }
        Value::String(s) => {
            out.push_str(s);
            out.push('\n');
        }
        _ => {}
    }
}

fn try_parse_json_object(text: &str) -> Option<StructuredReport> {
    let trimmed = text.trim();
    if let Ok(report) = serde_json::from_str::<StructuredReport>(trimmed) {
        return Some(report);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<StructuredReport>(&trimmed[start..=end]).ok()
}

fn extract_fenced_json_blocks(text: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut rest = text;
    while let Some(idx) = rest.find("```") {
        rest = &rest[idx + 3..];
        let body = if rest.starts_with("json") {
            rest = rest.trim_start_matches("json");
            rest = rest.trim_start_matches('\r');
            rest = rest.trim_start_matches('\n');
            rest
        } else {
            rest.trim_start_matches('\r').trim_start_matches('\n')
        };
        let Some(end) = body.find("```") else {
            break;
        };
        blocks.push(body[..end].trim().to_owned());
        rest = &body[end + 3..];
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_fenced_json_report() {
        let text = r#"Done.

```json
{
  "conclusion": "Added /healthz",
  "changes": ["src/main.rs"],
  "artifacts": [],
  "open_issues": ["needs auth later"]
}
```
"#;
        let report = parse_structured_report(text).expect("report");
        assert_eq!(report.conclusion, "Added /healthz");
        assert_eq!(report.changes, vec!["src/main.rs"]);
        assert_eq!(report.open_issues, vec!["needs auth later"]);
    }

    #[test]
    fn rejects_empty_conclusion() {
        let text = r#"{"conclusion":"","changes":[],"artifacts":[],"open_issues":[]}"#;
        assert!(parse_structured_report(text).is_none());
    }

    #[test]
    fn parses_stream_json_assistant_text() {
        let stdout = r#"
{"type":"assistant","message":{"content":[{"type":"text","text":"```json\n{\"conclusion\":\"ok\",\"changes\":[],\"artifacts\":[],\"open_issues\":[]}\n```"}]}}
{"type":"result","result":"ignored"}
"#;
        let report = parse_structured_report_from_stream_json(stdout).expect("report");
        assert_eq!(report.conclusion, "ok");
    }
}
