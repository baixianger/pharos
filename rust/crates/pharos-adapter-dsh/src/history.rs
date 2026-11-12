//! Cold-safe DSH journal → turn outcomes (Swift `DshSessionHistoryReader` subset).

use pharos_api::{NativeQuestionRequest, SessionGoal, SessionTodo, TodoStatus};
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

/// Todo-list or goal update parsed from a dsh `$events` / journal record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgressDelta {
    Todos(Vec<SessionTodo>),
    Goal(SessionGoal),
}

/// Pull a `todo/write` or `goal/change` out of a mux waterfall, a journal
/// record, or a raw golden frame. Returns `None` for HITL / turn events.
pub fn progress_delta(value: &Value) -> Option<ProgressDelta> {
    if let Some(todos) = find_todos(value) {
        return Some(ProgressDelta::Todos(todos));
    }
    if let Some(goal) = find_goal(value) {
        return Some(ProgressDelta::Goal(goal));
    }
    None
}

fn event_kind(value: &Value) -> Option<&str> {
    value
        .get("event")
        .and_then(|event| event.get("type"))
        .and_then(Value::as_str)
        .or_else(|| value.get("type").and_then(Value::as_str))
        .or_else(|| value.get("event").and_then(Value::as_str))
}

fn find_todos(value: &Value) -> Option<Vec<SessionTodo>> {
    walk_for(value, |node| {
        if event_kind(node) != Some("todo/write") {
            return None;
        }
        let data = node
            .get("event")
            .and_then(|event| event.get("data"))
            .or_else(|| node.get("data"))
            .unwrap_or(node);
        parse_todos_array(data.get("todos")?)
    })
}

fn find_goal(value: &Value) -> Option<SessionGoal> {
    walk_for(value, |node| {
        if event_kind(node) != Some("goal/change") {
            return None;
        }
        let data = node
            .get("event")
            .and_then(|event| event.get("data"))
            .or_else(|| node.get("data"))
            .unwrap_or(node);
        let goal = data.get("goal").unwrap_or(data);
        let objective = goal
            .get("objective")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())?;
        let status = goal
            .get("phase")
            .or_else(|| goal.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("active");
        Some(SessionGoal {
            objective: objective.to_owned(),
            status: status.to_owned(),
        })
    })
}

fn walk_for<T>(value: &Value, visit: impl Fn(&Value) -> Option<T> + Copy) -> Option<T> {
    if let Some(found) = visit(value) {
        return Some(found);
    }
    match value {
        Value::Object(map) => map.values().find_map(|child| walk_for(child, visit)),
        Value::Array(items) => items.iter().find_map(|child| walk_for(child, visit)),
        _ => None,
    }
}

fn parse_todos_array(value: &Value) -> Option<Vec<SessionTodo>> {
    let items = value.as_array()?;
    let todos = items
        .iter()
        .filter_map(|item| {
            let text = item
                .get("text")
                .or_else(|| item.get("content"))
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())?;
            let status = parse_todo_status(
                item.get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("pending"),
            );
            let priority = item
                .get("priority")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some(SessionTodo {
                text: text.to_owned(),
                status,
                priority,
            })
        })
        .collect::<Vec<_>>();
    if todos.is_empty() { None } else { Some(todos) }
}

fn parse_todo_status(raw: &str) -> TodoStatus {
    match raw {
        "pending" => TodoStatus::Pending,
        "inProgress" | "in_progress" => TodoStatus::InProgress,
        "completed" => TodoStatus::Completed,
        _ => TodoStatus::Unknown,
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
/// `approval/request`). Real captured shapes (2026-11-12):
///
/// - forwarded WS item: `{type:"item", streamId, value:{type:"waterfall",
///   event, eventId, agentId, request}}`;
/// - journal record: `{type:"event", event:{type, eventId?, data}}`, where the
///   Host may attach `clientId`/`context.clientId` at record or event level.
///
/// The frame keeps every correlation id the Host provided (`eventId`, `callId`,
/// `clientId`) so the adapter can answer on the real `$events/result` channel or
/// fail explicitly when the correlation is unavailable. No id is invented.
pub fn native_question_frames(records: &[Value], session_id: &str) -> Vec<NativeQuestionRequest> {
    let mut frames = Vec::new();
    for record in records {
        let Some(frame) = frame_from_record(record, session_id) else {
            continue;
        };
        frames.push(frame);
    }
    frames
}

fn frame_from_record(record: &Value, session_id: &str) -> Option<NativeQuestionRequest> {
    match record.get("type").and_then(Value::as_str) {
        // Raw forwarded WS item wrapping a waterfall.
        Some("item") => {
            let value = record.get("value")?;
            if value.get("type").and_then(Value::as_str) != Some("waterfall") {
                return None;
            }
            frame_from_waterfall(value, record, session_id)
        }
        // dsh journal record.
        Some("event") => {
            let event = record.get("event")?;
            frame_from_waterfall(event, record, session_id)
        }
        // A bare waterfall value.
        Some("waterfall") => frame_from_waterfall(record, record, session_id),
        _ => None,
    }
}

fn frame_from_waterfall(
    value: &Value,
    record: &Value,
    session_id: &str,
) -> Option<NativeQuestionRequest> {
    let typ = value
        .get("type")
        .filter(|kind| kind.as_str() != Some("waterfall"))
        .or_else(|| value.get("event"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let is_question = typ.contains("user-questions/request")
        || typ.contains("user-question/ask")
        || typ.contains("ask_user_question")
        || typ.contains("askuserquestion");
    let is_approval = typ.contains("approval/request");
    if !is_question && !is_approval {
        return None;
    }
    let mut payload = value
        .get("request")
        .or_else(|| value.get("data"))
        .or_else(|| value.get("payload"))
        .cloned()
        .unwrap_or_else(|| value.clone());
    let event_id = find_correlation(
        &[value, record],
        &["eventId", "id"],
        &["/event/eventId", "/value/eventId"],
    );
    let call_id = find_correlation(
        &[value, record],
        &["callId"],
        &[
            "/request/callId",
            "/data/callId",
            "/payload/callId",
            "/event/callId",
        ],
    )
    .or_else(|| payload.get("callId").cloned());
    let client_id = client_id_from(&[value, record]).or_else(|| client_id_from(&[&payload]));
    let agent_id = value
        .get("agentId")
        .cloned()
        .or_else(|| record.get("agentId").cloned());
    let native_id = event_id
        .clone()
        .or_else(|| call_id.clone())
        .unwrap_or(Value::Null);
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
        if let Some(agent_id) = agent_id {
            map.insert("agentId".into(), agent_id);
        }
    }
    Some(NativeQuestionRequest {
        native_id,
        method: typ.to_owned(),
        payload,
        session_id: session_id.to_owned(),
    })
}

fn find_correlation(values: &[&Value], keys: &[&str], pointers: &[&str]) -> Option<Value> {
    for value in values {
        for key in keys {
            if let Some(found) = value.get(*key).filter(|found| !found.is_null()) {
                return Some(found.clone());
            }
        }
        for pointer in pointers {
            if let Some(found) = value.pointer(pointer).filter(|found| !found.is_null()) {
                return Some(found.clone());
            }
        }
    }
    None
}

/// Find the dsh event-stream `clientId` wherever a captured frame carries it:
/// top-level event, record, `context`, forwarded-event envelope, or payload.
///
/// The authoritative source is the `$events` stream `ready` frame
/// (`{type:"ready", clientId, host}`); journal records only carry it when the
/// Host attached it. Never fabricate one.
pub fn client_id_from(values: &[&Value]) -> Option<Value> {
    for value in values {
        for pointer in [
            "/clientId",
            "/remoteClientId",
            "/answerClientId",
            "/context/clientId",
            "/value/clientId",
            "/value/context/clientId",
            "/event/clientId",
            "/request/clientId",
            "/data/clientId",
            "/payload/clientId",
        ] {
            if let Some(found) = value
                .pointer(pointer)
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
            {
                return Some(Value::String(found.to_owned()));
            }
        }
    }
    None
}

/// Parse the dsh `$events` stream opening frame for its `clientId`.
///
/// `{type:"ready", clientId, host}` is delivered as the first item of the
/// forwarded-event stream (`{type:"item", value:{type:"ready", ...}}`). A
/// transport that can open that stream binds the id here; without it the
/// adapter fails explicitly instead of inventing a correlation.
pub fn ready_client_id(frame: &Value) -> Option<String> {
    let value = frame.get("value").unwrap_or(frame);
    if value.get("type").and_then(Value::as_str) != Some("ready") {
        return None;
    }
    client_id_from(&[value]).and_then(|id| id.as_str().map(str::to_owned))
}

#[cfg(test)]
mod native_tests {
    use super::*;
    use serde_json::json;

    /// Real captured shape (redacted): raw forwarded `$events` item.
    fn forwarded_question() -> Value {
        json!({
            "type": "item",
            "streamId": "ebedfca6-41a3-41cc-8e1f-545822d2befc",
            "value": {
                "type": "waterfall",
                "event": "user-questions/request",
                "eventId": "79e47121-02b6-4988-88a0-e61cc7a76379",
                "agentId": "session-a00e0d8d-2153-47fb-9501-6874726ce02c",
                "request": {
                    "questions": [
                        {"id": "api_key", "question": "The CLI needs an API token.", "header": "TEST_API_KEY"},
                        {"id": "features", "question": "Features", "options": [{"label": "greeting"}], "multiSelect": true}
                    ]
                }
            }
        })
    }

    #[test]
    fn forwarded_question_keeps_event_id_and_questions() {
        let frames = native_question_frames(&[forwarded_question()], "session-1");
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].method, "user-questions/request");
        assert_eq!(frames[0].session_id, "session-1");
        assert_eq!(
            frames[0].native_id,
            json!("79e47121-02b6-4988-88a0-e61cc7a76379")
        );
        assert_eq!(
            frames[0].payload["eventId"],
            "79e47121-02b6-4988-88a0-e61cc7a76379"
        );
        assert_eq!(frames[0].payload["questions"][0]["id"], "api_key");
    }

    #[test]
    fn journal_record_client_id_is_merged_from_every_real_path() {
        for (record, label) in [
            (
                json!({
                    "type": "event",
                    "event": {"type": "user-questions/request", "eventId": "ev-1", "data": {"callId": "call_1", "questions": [{"id": "q", "question": "Q?"}]}},
                    "clientId": "client-record"
                }),
                "record",
            ),
            (
                json!({
                    "type": "event",
                    "event": {"type": "user-questions/request", "eventId": "ev-1", "clientId": "client-event", "data": {"callId": "call_1", "questions": [{"id": "q", "question": "Q?"}]}}
                }),
                "event",
            ),
            (
                json!({
                    "type": "event",
                    "event": {"type": "user-questions/request", "eventId": "ev-1", "data": {"callId": "call_1", "questions": [{"id": "q", "question": "Q?"}]}},
                    "context": {"clientId": "client-context"}
                }),
                "context",
            ),
        ] {
            let expected_client = format!("client-{label}");
            let frames = native_question_frames(&[record], "s");
            assert_eq!(frames.len(), 1, "{label}");
            assert_eq!(
                frames[0].payload["clientId"],
                json!(expected_client),
                "{label}"
            );
            assert_eq!(frames[0].payload["callId"], "call_1");
            assert_eq!(frames[0].payload["eventId"], "ev-1");
        }
    }

    #[test]
    fn ready_frame_supplies_the_event_stream_client_id() {
        let ready = json!({
            "type": "item",
            "streamId": "ebedfca6",
            "value": {"type": "ready", "clientId": "e23be0e3-97ba-49cb-81d8-0c6c7b05edc0", "host": {"home": "/home/box"}}
        });
        assert_eq!(
            ready_client_id(&ready).as_deref(),
            Some("e23be0e3-97ba-49cb-81d8-0c6c7b05edc0")
        );
        assert!(ready_client_id(&json!({"type": "item", "value": {"type": "emit"}})).is_none());
    }

    #[test]
    fn approval_frame_keeps_the_same_correlation() {
        let record = json!({
            "type": "event",
            "event": {
                "type": "approval/request",
                "eventId": "d6a25810-6a0b-468d-bac2-79170142a018",
                "data": {"callId": "call_b5e9197e", "toolName": "bash", "reason": "install outside workspace"}
            },
            "clientId": "client-7"
        });
        let frames = native_question_frames(&[record], "s");
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].method, "approval/request");
        assert_eq!(
            frames[0].payload["eventId"],
            "d6a25810-6a0b-468d-bac2-79170142a018"
        );
        assert_eq!(frames[0].payload["clientId"], "client-7");
        assert_eq!(frames[0].payload["callId"], "call_b5e9197e");
    }

    #[test]
    fn turn_records_are_not_native_frames() {
        let records = vec![json!({"type": "event", "event": {"type": "turn/end", "data": {}}})];
        assert!(native_question_frames(&records, "s").is_empty());
    }

    #[test]
    fn todo_write_golden_parses_statuses() {
        let record = json!({
            "type": "event",
            "event": {
                "type": "todo/write",
                "seq": 85,
                "data": {
                    "todos": [
                        {"content": "Ask the user", "status": "completed"},
                        {"content": "Install a copy", "status": "in_progress"},
                        {"content": "Verify", "status": "pending"}
                    ]
                }
            }
        });
        match progress_delta(&record) {
            Some(ProgressDelta::Todos(todos)) => {
                assert_eq!(todos.len(), 3);
                assert_eq!(todos[0].text, "Ask the user");
                assert_eq!(todos[0].status, TodoStatus::Completed);
                assert_eq!(todos[1].status, TodoStatus::InProgress);
                assert_eq!(todos[2].status, TodoStatus::Pending);
            }
            other => panic!("expected todos, got {other:?}"),
        }
    }

    #[test]
    fn goal_change_golden_parses_objective() {
        let record = json!({
            "type": "event",
            "event": {
                "type": "goal/change",
                "data": {
                    "operation": "create",
                    "goal": {
                        "objective": "Land the live E2E",
                        "phase": "active"
                    }
                }
            }
        });
        match progress_delta(&record) {
            Some(ProgressDelta::Goal(goal)) => {
                assert_eq!(goal.objective, "Land the live E2E");
                assert_eq!(goal.status, "active");
            }
            other => panic!("expected goal, got {other:?}"),
        }
    }

    #[test]
    fn waterfall_wrapped_todo_is_found() {
        let value = json!({
            "type": "event",
            "event": {
                "type": "todo/write",
                "data": {"todos": [{"text": "One", "status": "pending"}]}
            }
        });
        assert!(matches!(
            progress_delta(&value),
            Some(ProgressDelta::Todos(_))
        ));
        assert!(progress_delta(&json!({"type":"event","event":{"type":"turn/end"}})).is_none());
    }
}
