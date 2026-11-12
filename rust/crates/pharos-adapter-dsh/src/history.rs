//! Cold-safe DSH journal → turn outcomes (Swift `DshSessionHistoryReader` subset).

use pharos_api::NativeQuestionRequest;
use pharos_codex_adapter::{TurnOutcome, TurnStatus};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnRecord {
    pub number: u32,
    pub status: TurnStatus,
    pub raw_status: String,
    pub assistant_text: String,
    pub vendor_error: Option<String>,
}

impl TurnRecord {
    pub fn turn_id(&self) -> String {
        format!("turn_{}", self.number)
    }

    pub fn into_outcome(self) -> TurnOutcome {
        TurnOutcome {
            turn_id: self.turn_id(),
            status: self.status,
            raw_status: self.raw_status,
            assistant_text: self.assistant_text,
            vendor_error: self.vendor_error,
        }
    }
}

/// Parse `session/page` records into turns (oldest→newest expected).
pub fn parse_turns(records: &[Value]) -> Vec<TurnRecord> {
    let mut turns: Vec<TurnRecord> = Vec::new();
    for record in records {
        if record.get("type").and_then(Value::as_str) != Some("event") {
            continue;
        }
        let event = match record.get("event") {
            Some(event) => event,
            None => continue,
        };
        let typ = event.get("type").and_then(Value::as_str).unwrap_or("");
        let data = event.get("data").cloned().unwrap_or(json_object());
        match typ {
            "turn/start" => {
                let number = data
                    .get("turn")
                    .and_then(Value::as_u64)
                    .unwrap_or((turns.len() as u64) + 1) as u32;
                turns.push(TurnRecord {
                    number,
                    status: TurnStatus::InProgress,
                    raw_status: "inProgress".into(),
                    assistant_text: String::new(),
                    vendor_error: None,
                });
            }
            "assistant/message" => {
                if let Some(turn) = turns.last_mut() {
                    turn.assistant_text.push_str(&extract_assistant_text(&data));
                }
            }
            "turn/end" => {
                if let Some(turn) = turns.last_mut() {
                    let reason = data
                        .pointer("/reason/kind")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    let (status, raw) = map_end_reason(reason);
                    turn.status = status;
                    turn.raw_status = raw;
                    if matches!(status, TurnStatus::Failed) {
                        turn.vendor_error = Some(format!("turn/end reason={reason}"));
                    }
                }
            }
            _ => {}
        }
    }
    turns
}

fn json_object() -> Value {
    Value::Object(Default::default())
}

fn map_end_reason(reason: &str) -> (TurnStatus, String) {
    match reason {
        "stop" | "finish" | "done" | "completed" => (TurnStatus::Completed, "completed".into()),
        // `aborted` is what dsh 0.2.2-rc.1 emits after session/cancel.
        "interrupt" | "interrupted" | "cancelled" | "cancel" | "aborted" => {
            (TurnStatus::Interrupted, reason.into())
        }
        other => (TurnStatus::Failed, other.into()),
    }
}

fn extract_assistant_text(data: &Value) -> String {
    let mut out = String::new();
    let content = data
        .pointer("/message/content")
        .or_else(|| data.get("content"))
        .and_then(Value::as_array);
    if let Some(items) = content {
        for item in items {
            append_content_item(&mut out, item);
        }
    }
    if let Some(stream) = data.get("stream").and_then(Value::as_array) {
        for item in stream {
            let typ = item.get("type").and_then(Value::as_str).unwrap_or("");
            match typ {
                "text-chunks" => {
                    if let Some(chunks) = item.get("chunks").and_then(Value::as_array) {
                        for chunk in chunks {
                            if let Some(text) = chunk.as_str() {
                                out.push_str(text);
                            }
                        }
                    }
                }
                "text" => {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        out.push_str(text);
                    }
                }
                _ => {}
            }
        }
    }
    out
}

fn append_content_item(out: &mut String, item: &Value) {
    match item.get("type").and_then(Value::as_str) {
        Some("text") => {
            if let Some(text) = item.get("text").and_then(Value::as_str) {
                out.push_str(text);
            }
        }
        Some("text-chunks") => {
            if let Some(chunks) = item.get("chunks").and_then(Value::as_array) {
                for chunk in chunks {
                    if let Some(text) = chunk.as_str() {
                        out.push_str(text);
                    }
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_completed_turn_with_text() {
        let records = vec![
            json!({"type":"event","event":{"type":"turn/start","data":{"turn":1}}}),
            json!({"type":"event","event":{"type":"assistant/message","data":{
                "message":{"content":[{"type":"text","text":"HELLO"}]}
            }}}),
            json!({"type":"event","event":{"type":"turn/end","data":{"turn":1,"reason":{"kind":"stop"}}}}),
        ];
        let turns = parse_turns(&records);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].status, TurnStatus::Completed);
        assert_eq!(turns[0].assistant_text, "HELLO");
        assert_eq!(turns[0].turn_id(), "turn_1");
    }

    #[test]
    fn aborted_maps_to_interrupted_never_completed() {
        let records = vec![
            json!({"type":"event","event":{"type":"turn/start","data":{"turn":2}}}),
            json!({"type":"event","event":{"type":"turn/end","data":{"turn":2,"reason":{"kind":"aborted"}}}}),
        ];
        let turns = parse_turns(&records);
        assert_eq!(turns[0].status, TurnStatus::Interrupted);
        assert_ne!(turns[0].status, TurnStatus::Completed);
    }
}

/// Extract provider-native question/permission frames from a dsh
/// `session/page` record batch.
///
/// dsh exposes these as Cordis waterfall events (`user-questions/request`,
/// `approval/request`). The frame keeps every correlation id the Host provided
/// (`eventId`, `callId`, and — when exposed — `clientId`) so the adapter can
/// answer on the real `$events/result` channel or fail explicitly when the
/// correlation is unavailable.
pub fn native_question_frames(records: &[Value], session_id: &str) -> Vec<NativeQuestionRequest> {
    let mut frames = Vec::new();
    for record in records {
        if record.get("type").and_then(Value::as_str) != Some("event") {
            continue;
        }
        let Some(event) = record.get("event") else {
            continue;
        };
        let typ = event
            .get("type")
            .or_else(|| event.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let is_question = typ.contains("user-questions/request")
            || typ.contains("user-question/ask")
            || typ.contains("ask_user_question")
            || typ.contains("askuserquestion");
        let is_approval = typ.contains("approval/request");
        if !is_question && !is_approval {
            continue;
        }
        let mut payload = event
            .get("data")
            .or_else(|| event.get("payload"))
            .cloned()
            .unwrap_or_else(|| event.clone());
        let event_id = event
            .get("eventId")
            .or_else(|| event.get("id"))
            .or_else(|| payload.get("eventId"))
            .cloned();
        let call_id = payload
            .get("callId")
            .or_else(|| event.get("callId"))
            .cloned();
        let client_id = event
            .get("clientId")
            .or_else(|| payload.get("clientId"))
            .cloned();
        let native_id = event_id
            .clone()
            .or_else(|| call_id.clone())
            .unwrap_or(Value::Null);
        // Keep callId for `$events/result` correlation and record the event
        // type so the mapper can recognise the frame.
        if let Value::Object(map) = &mut payload {
            if let Some(event_id) = event_id {
                map.insert("eventId".into(), event_id);
            }
            if let Some(call_id) = call_id {
                map.insert("callId".into(), call_id);
            }
            if let Some(client_id) = client_id {
                map.insert("clientId".into(), client_id);
            }
        }
        frames.push(NativeQuestionRequest {
            native_id,
            method: typ.to_owned(),
            payload,
            session_id: session_id.to_owned(),
        });
    }
    frames
}

#[cfg(test)]
mod native_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_question_and_approval_frames_with_correlation() {
        let records = vec![
            json!({"type": "event", "event": {"type": "turn/start", "data": {"turn": 1}}}),
            json!({
                "type": "event",
                "event": {
                    "type": "user-questions/request",
                    "eventId": "79e47121",
                    "clientId": "client-7",
                    "data": {
                        "callId": "call_a6d9",
                        "intent": "ask_user",
                        "questions": [
                            {"id": "api_key", "question": "API token"},
                            {"id": "features", "question": "Features", "options": ["greeting"], "multiSelect": true}
                        ]
                    }
                }
            }),
            json!({
                "type": "event",
                "event": {
                    "type": "approval/request",
                    "eventId": "ev-2",
                    "data": {"callId": "call_bash", "toolName": "bash", "reason": "install outside workspace"}
                }
            }),
        ];
        let frames = native_question_frames(&records, "session-1");
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].method, "user-questions/request");
        assert_eq!(frames[0].session_id, "session-1");
        assert_eq!(frames[0].native_id, json!("79e47121"));
        assert_eq!(frames[0].payload["callId"], "call_a6d9");
        assert_eq!(frames[0].payload["clientId"], "client-7");
        assert_eq!(frames[0].payload["questions"][0]["id"], "api_key");
        assert_eq!(frames[1].method, "approval/request");
        assert_eq!(frames[1].payload["toolName"], "bash");
    }

    #[test]
    fn turn_records_are_not_native_frames() {
        let records = vec![json!({"type": "event", "event": {"type": "turn/end", "data": {}}})];
        assert!(native_question_frames(&records, "s").is_empty());
    }
}
