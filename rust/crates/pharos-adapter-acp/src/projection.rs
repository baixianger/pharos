//! Ordered, source-derived ACP turn projection.
use crate::diff::{CapturedDiff, captured_diff, render_unified_diff};
use pharos_api::{ToolCallStatus, TurnPart};
use serde_json::{Value, json};
use std::collections::HashMap;

/// One chunk stream observed inside a prompt turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkKind {
    Text,
    Reasoning,
}

/// Ordered [`TurnPart`] accumulation for **one** Cursor ACP prompt turn.
///
/// Fed from the real `session/update` notification stream (agent message and
/// thought chunks, `tool_call` / `tool_call_update`, `usage_update`). Contiguous
/// chunks of the same kind become one part; a tool call or any other boundary
/// closes the current chunk part, matching the real capture's event order.
/// Vendor field names (`sessionUpdate`, `toolCallId`, `rawInput`, `rawOutput`,
/// `content[].type == "diff"`, `used`/`size`) live here only and every value is
/// taken from the frame — nothing is invented, and cost is never derived.
#[derive(Debug, Default)]
pub struct AcpTurnParts {
    parts: Vec<TurnPart>,
    /// `toolCallId` → index into `parts` (tool_call then tool_call_update).
    tools: HashMap<String, usize>,
    open_text: Option<usize>,
    open_reasoning: Option<usize>,
    usage: Option<TurnPart>,
}

impl AcpTurnParts {
    pub fn ingest_update(&mut self, update: &Value) {
        let Some(session_update) = update.get("sessionUpdate").and_then(Value::as_str) else {
            return;
        };
        match session_update {
            "agent_message_chunk" => {
                let text = update
                    .pointer("/content/text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                self.append_chunk(ChunkKind::Text, text);
            }
            "agent_thought_chunk" => {
                let text = update
                    .pointer("/content/text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                self.append_chunk(ChunkKind::Reasoning, text);
            }
            "tool_call" => self.on_tool_call(update),
            "tool_call_update" => self.on_tool_call_update(update),
            "usage_update" => self.on_usage(update),
            // `user_message_chunk` (replayed user input — the session layer owns
            // UserText), plan/config/session-info updates: boundaries only. Plan
            // data is a right-panel section, not a turn part.
            _ => self.close_chunks(),
        }
    }

    fn close_chunks(&mut self) {
        self.open_text = None;
        self.open_reasoning = None;
    }

    fn append_chunk(&mut self, kind: ChunkKind, text: &str) {
        if text.is_empty() {
            return;
        }
        let open = match kind {
            ChunkKind::Text => self.open_text,
            ChunkKind::Reasoning => self.open_reasoning,
        };
        if let Some(index) = open {
            match &mut self.parts[index] {
                TurnPart::Text { text: slot } if kind == ChunkKind::Text => {
                    slot.push_str(text);
                    return;
                }
                TurnPart::Reasoning { text: slot, .. } if kind == ChunkKind::Reasoning => {
                    slot.push_str(text);
                    return;
                }
                _ => {}
            }
        }
        let index = self.parts.len();
        match kind {
            ChunkKind::Text => {
                self.parts.push(TurnPart::Text {
                    text: text.to_owned(),
                });
                self.open_text = Some(index);
                self.open_reasoning = None;
            }
            ChunkKind::Reasoning => {
                self.parts.push(TurnPart::Reasoning {
                    text: text.to_owned(),
                    summary: None,
                });
                self.open_reasoning = Some(index);
                self.open_text = None;
            }
        }
    }

    fn on_tool_call(&mut self, update: &Value) {
        let Some(tool_call_id) = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        self.close_chunks();
        let kind = update.get("kind").and_then(Value::as_str).unwrap_or("");
        let name = acp_tool_name(kind);
        let status = acp_tool_status(update.get("status").and_then(Value::as_str))
            .unwrap_or(ToolCallStatus::Preparing);
        let index = match self.tools.get(tool_call_id).copied() {
            Some(index) => index,
            None => {
                let index = self.parts.len();
                self.parts.push(TurnPart::ToolCall {
                    call_id: tool_call_id.to_owned(),
                    name: name.clone(),
                    status,
                    input: None,
                    output: None,
                    exit_code: None,
                    diff: None,
                    error: None,
                    meta: None,

                subagent: None,});
                self.tools.insert(tool_call_id.to_owned(), index);
                index
            }
        };
        if let TurnPart::ToolCall {
            name: name_slot,
            status: status_slot,
            input: input_slot,
            ..
        } = &mut self.parts[index]
        {
            *name_slot = name;
            *status_slot = status;
            if let Some(input) = raw_input(update) {
                *input_slot = Some(input);
            }
        }
        // ACP permits initial tool_call frames to include content and output.
        self.on_tool_call_update(update);
    }

    fn on_tool_call_update(&mut self, update: &Value) {
        let Some(tool_call_id) = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        self.close_chunks();
        let kind = update.get("kind").and_then(Value::as_str).unwrap_or("");
        let index = match self.tools.get(tool_call_id).copied() {
            Some(index) => index,
            None => {
                let index = self.parts.len();
                self.parts.push(TurnPart::ToolCall {
                    call_id: tool_call_id.to_owned(),
                    name: acp_tool_name(kind),
                    status: ToolCallStatus::Preparing,
                    input: None,
                    output: None,
                    exit_code: None,
                    diff: None,
                    error: None,
                    meta: None,

                subagent: None,});
                self.tools.insert(tool_call_id.to_owned(), index);
                index
            }
        };
        let status = acp_tool_status(update.get("status").and_then(Value::as_str));
        let input = raw_input(update);
        let (output, exit_code) = raw_output(update);
        // Captured ACP diff block(s) → the provider's old/new file contents. The
        // unified rendering reuses the right-panel mapper so both surfaces agree;
        // the raw block values also ride along as opaque `meta`.
        let captured = captured_diff(update);
        let diff = captured
            .as_ref()
            .and_then(|diff| render_unified_diff(diff.path.unwrap_or_default(), diff));
        let meta = captured.as_ref().map(captured_diff_meta);
        if let TurnPart::ToolCall {
            name,
            status: status_slot,
            input: input_slot,
            output: output_slot,
            exit_code: exit_code_slot,
            diff: diff_slot,
            meta: meta_slot,
            ..
        } = &mut self.parts[index]
        {
            if !kind.is_empty() {
                *name = acp_tool_name(kind);
            }
            if let Some(status) = status {
                *status_slot = status;
            }
            if let Some(input) = input {
                *input_slot = Some(input);
            }
            if let Some(output) = output {
                *output_slot = Some(output);
            }
            if let Some(exit_code) = exit_code {
                *exit_code_slot = Some(exit_code);
            }
            if let Some(diff) = diff {
                *diff_slot = Some(diff);
            }
            if let Some(meta) = meta {
                *meta_slot = Some(meta);
            }
        }
    }

    fn on_usage(&mut self, update: &Value) {
        let used = update.get("used").and_then(Value::as_u64);
        let size = update.get("size").and_then(Value::as_u64);
        if used.is_none() && size.is_none() {
            return;
        }
        // Cursor's `usage_update.cost` is a vendor USD amount, not a token count:
        // the turn-part model has no money field, so it is deliberately not mapped
        // here (cost is right-panel section data, never token-derived).
        self.usage = Some(TurnPart::Usage {
            input_tokens: None,
            output_tokens: None,
            cached_input_tokens: None,
            reasoning_tokens: None,
            context_window: size,
            used_tokens: used,
            provider: None,
            model: None,
        });
    }

    /// Final ordered part list for the turn (one trailing `usage` part when the
    /// vendor reported token usage).
    pub fn finish(&self) -> Vec<TurnPart> {
        let mut parts = self.parts.clone();
        if let Some(usage) = &self.usage {
            parts.push(usage.clone());
        }
        parts
    }
}

/// Provider-native ACP tool kind → the part's tool name.
///
/// The real capture only proves `execute` and `edit`; the edit family names are
/// the ones the task fixes (`str_replace` behaves as an edit), everything else
/// keeps the provider's own kind verbatim.
fn acp_tool_name(kind: &str) -> String {
    match kind {
        "execute" | "terminal" => "bash".to_owned(),
        "edit" | "str_replace" => "edit".to_owned(),
        "write" => "write".to_owned(),
        "read" => "read".to_owned(),
        "search" => "search".to_owned(),
        "" => "tool".to_owned(),
        other => other.to_owned(),
    }
}

/// ACP tool status → provider-neutral status (`None` when the frame carries none,
/// so an update never resets a known status).
fn acp_tool_status(raw: Option<&str>) -> Option<ToolCallStatus> {
    match raw {
        Some("pending") => Some(ToolCallStatus::Preparing),
        Some("in_progress") | Some("inProgress") | Some("running") => Some(ToolCallStatus::Running),
        Some("completed") | Some("complete") | Some("done") => Some(ToolCallStatus::Completed),
        Some("failed") | Some("error") | Some("errored") => Some(ToolCallStatus::Failed),
        Some("cancelled") | Some("canceled") | Some("interrupted") => {
            Some(ToolCallStatus::Interrupted)
        }
        _ => None,
    }
}

/// Serialized captured `rawInput` (the provider's own tool arguments) as the raw
/// JSON arguments string.
fn raw_input(update: &Value) -> Option<String> {
    update.get("rawInput").map(Value::to_string)
}

/// Captured `rawOutput` → `(stdout ++ stderr verbatim, exitCode)`.
fn raw_output(update: &Value) -> (Option<String>, Option<i64>) {
    let raw = update.get("rawOutput");
    let Some(raw_output) = raw.filter(|v| v.get("stdout").is_some() || v.get("stderr").is_some()) else {
        let texts: Vec<&str> = update.get("content").and_then(Value::as_array).into_iter().flatten()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("content"))
            .filter_map(|item| item.get("content"))
            .filter(|content| content.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|content| content.get("text").and_then(Value::as_str)).collect();
        return ((!texts.is_empty()).then(|| texts.join("\n")), None);
    };
    let stdout = raw_output
        .get("stdout")
        .and_then(Value::as_str)
        .unwrap_or("");
    let stderr = raw_output
        .get("stderr")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut combined = String::with_capacity(stdout.len() + stderr.len());
    combined.push_str(stdout);
    combined.push_str(stderr);
    (
        Some(combined),
        raw_output.get("exitCode").and_then(Value::as_i64),
    )
}

/// Verbatim captured diff values (`path`/`oldText`/`newText`) as opaque meta; only
/// fields the frame actually carries are included.
fn captured_diff_meta(diff: &CapturedDiff<'_>) -> Value {
    let mut entry = serde_json::Map::new();
    if let Some(path) = diff.path {
        entry.insert("path".to_owned(), Value::from(path));
    }
    if let Some(old_text) = diff.old_text {
        entry.insert("oldText".to_owned(), Value::from(old_text));
    }
    if let Some(new_text) = diff.new_text {
        entry.insert("newText".to_owned(), Value::from(new_text));
    }
    json!({ "diffs": [Value::Object(entry)] })
}

#[cfg(test)]
mod tests {
    use super::*;
    // -- Phase 3b: real ACP capture → ordered TurnParts ---------------------

    /// Trimmed real capture `live/cursor-acp/acp-events.jsonl`: every
    /// `session/update` frame of the one real `session/prompt` turn, in wire order,
    /// plus the real prompt result. The `session/load` replay frames that the CLI
    /// sends afterwards are deliberately not part of the prompt turn.
    const PHASE3B_CURSOR_TURN: &str =
        include_str!("../tests/fixtures/phase3b/cursor-acp-turn.jsonl");

    const EDIT_PATH: &str =
        "/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/cursor-acp/scratch/hello.txt";
    const EDIT_CALL_ID: &str =
        "call-5af45091-10d2-489f-b751-fb8c9c2bbe84-0\nfc_a48c83da-3d07-90f8-aa59-30fb5ff4b1d1_0";
    const EXEC_CALL_ID: &str =
        "call-5af45091-10d2-489f-b751-fb8c9c2bbe84-1\nfc_a48c83da-3d07-90f8-aa59-30fb5ff4b1d1_1";

    fn replay_real_acp_turn() -> (Vec<TurnPart>, Option<String>) {
        let mut parts = AcpTurnParts::default();
        let mut stop_reason = None;
        for line in PHASE3B_CURSOR_TURN
            .lines()
            .filter(|line| !line.trim().is_empty())
        {
            let frame: Value = serde_json::from_str(line).expect("captured ACP frame");
            if frame.get("method").and_then(Value::as_str) == Some("session/update") {
                let update = frame.pointer("/params/update").expect("captured update");
                parts.ingest_update(update);
            } else if let Some(reason) = frame.pointer("/result/stopReason").and_then(Value::as_str)
            {
                stop_reason = Some(reason.to_owned());
            }
        }
        (parts.finish(), stop_reason)
    }

    #[test]
    fn real_acp_turn_maps_ordered_reasoning_text_edit_bash_parts() {
        let (parts, stop_reason) = replay_real_acp_turn();
        assert_eq!(stop_reason.as_deref(), Some("end_turn"));
        // Contiguous chunk runs collapse into one part; the tool calls split them.
        assert_eq!(parts.len(), 6);
        assert_eq!(
            parts[0],
            TurnPart::Reasoning {
                text: "The user wants me to:\n1. Create hello.txt containing 'hi'\n\nThen run git status and pwd. Reply done.".to_owned(),
                summary: None,
            }
        );
        assert_eq!(
            parts[1],
            TurnPart::Text {
                text: "Creating `hello.txt`, then running `git status` and `pwd`.".to_owned(),
            }
        );
        match &parts[2] {
            TurnPart::ToolCall {
                call_id,
                name,
                status,
                input,
                output,
                exit_code,
                diff,
                meta,
                error,
                ..
            } => {
                assert_eq!(call_id, EDIT_CALL_ID);
                assert_eq!(name, "edit");
                assert_eq!(*status, ToolCallStatus::Completed);
                assert_eq!(
                    input.as_deref(),
                    Some(
                        "{\"path\":\"/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/cursor-acp/scratch/hello.txt\"}"
                    )
                );
                assert_eq!(*output, None);
                assert_eq!(*exit_code, None);
                assert_eq!(*error, None);
                // Faithful unified rendering of the captured `oldText`/`newText`
                // block (the same renderer the right-panel artifacts section uses):
                // headers/hunk markers only, no invented content lines.
                let expected_diff = format!(
                    "--- /dev/null\n+++ {EDIT_PATH}\n@@ -0,0 +1,2 @@\n+++ b/{EDIT_PATH}\n+hi\n"
                );
                assert_eq!(diff.as_deref(), Some(expected_diff.as_str()));
                // Verbatim captured diff values ride along as opaque meta.
                assert_eq!(
                    meta,
                    &Some(json!({
                        "diffs": [{
                            "path": EDIT_PATH,
                            "oldText": "-- /dev/null",
                            "newText": format!("++ b/{EDIT_PATH}\nhi"),
                        }]
                    }))
                );
            }
            other => panic!("expected edit tool call, got {other:?}"),
        }
        match &parts[3] {
            TurnPart::ToolCall {
                call_id,
                name,
                status,
                input,
                output,
                exit_code,
                ..
            } => {
                assert_eq!(call_id, EXEC_CALL_ID);
                assert_eq!(name, "bash");
                assert_eq!(*status, ToolCallStatus::Completed);
                assert_eq!(
                    input.as_deref(),
                    Some("{\"command\":\"git status && pwd\"}")
                );
                // Exact captured stdout, verbatim (stderr was empty in the capture).
                assert_eq!(
                    output.as_deref(),
                    Some(
                        "On branch master\nUntracked files:\n  (use \"git add <file>...\" to include in what will be committed)\n\thello.txt\n\nnothing added to commit but untracked files present (use \"git add\" to track)\n/workspace/tmp/pharos-dsh-right-panel-2026-11-13/live/cursor-acp/scratch\n"
                    )
                );
                assert_eq!(*exit_code, Some(0));
            }
            other => panic!("expected bash tool call, got {other:?}"),
        }
        assert_eq!(
            parts[4],
            TurnPart::Reasoning {
                text: "Done. User asked to reply \"done\" - keep it concise.".to_owned(),
                summary: None,
            }
        );
        assert_eq!(
            parts[5],
            TurnPart::Text {
                text: "done".to_owned(),
            }
        );
    }

    #[test]
    fn acp_usage_update_maps_token_counts_and_never_money() {
        // Mapper-only test: the committed `live/cursor-acp/acp-events.jsonl` turn
        // carries no `usage_update` frame, so this uses the same `used`/`size`
        // shape the already-committed right-panel mapper consumes. The vendor
        // USD `cost` block has no field in the turn-part model and is dropped
        // (never token-derived).
        let mut parts = AcpTurnParts::default();
        parts.ingest_update(&json!({
            "sessionUpdate": "usage_update",
            "used": 1234,
            "size": 200000,
            "cost": {"amount": 0.01, "currency": "USD"},
        }));
        assert_eq!(
            parts.finish(),
            vec![TurnPart::Usage {
                input_tokens: None,
                output_tokens: None,
                cached_input_tokens: None,
                reasoning_tokens: None,
                context_window: Some(200000),
                used_tokens: Some(1234),
                provider: None,
                model: None,
            }]
        );
    }

    #[test]
    fn acp_tool_errors_and_cancelled_status_are_never_completed() {
        // Tool status mapping is provider-vocabulary only; cancelled is not success.
        let mut parts = AcpTurnParts::default();
        parts.ingest_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-1",
            "kind": "execute",
            "status": "pending",
            "rawInput": {"command": "false"},
        }));
        parts.ingest_update(&json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "status": "cancelled",
        }));
        match parts.finish().as_slice() {
            [TurnPart::ToolCall { name, status, .. }] => {
                assert_eq!(name, "bash");
                assert_eq!(*status, ToolCallStatus::Interrupted);
            }
            other => panic!("expected one interrupted bash call, got {other:?}"),
        }
    }
}
