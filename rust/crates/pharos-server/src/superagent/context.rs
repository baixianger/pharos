//! Content-free estimates of the actual Rig request components.
//!
//! Each complete message is counted once as serialized Rig JSON. A mixed
//! assistant turn containing a tool call is counted entirely as tool calls;
//! similarly, a user message containing a tool result is entirely a result.
//! These bytes exclude request-envelope overhead and provider transformations;
//! dividing each category by four and rounding up is an estimate, not the
//! provider's tokenizer or usage. The total is the sum of those estimates.
use rig_core::completion::{message::{AssistantContent, Message, UserContent}, CompletionRequest};
use rig_core::serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(crate = "rig_core::serde", rename_all = "camelCase")]
pub struct ContextBreakdown {
    pub method: String,
    pub estimated_tokens: u64,
    pub serialized_bytes: u64,
    pub parts: Vec<ContextPart>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(crate = "rig_core::serde", rename_all = "camelCase")]
pub struct ContextPart {
    pub kind: String,
    pub serialized_bytes: u64,
    pub estimated_tokens: u64,
    pub item_count: u64,
}

fn estimate(bytes: u64) -> u64 { bytes / 4 + u64::from(bytes % 4 != 0) }

impl ContextBreakdown {
    /// Reclassify one Coordinator-verified snapshot message. The caller must
    /// prove provenance and that this exact message was counted as history.
    pub(crate) fn mark_trusted_summary(&mut self, serialized_message: &str) -> Result<(), String> {
        let message: Message = serde_json::from_str(serialized_message).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec(&message).map_err(|e| e.to_string())?.len() as u64;
        let history = self.parts.iter().position(|p| p.kind == "chatHistory").ok_or("missing chatHistory")?;
        let summary = self.parts.iter().position(|p| p.kind == "conversationSummary").ok_or("missing conversationSummary")?;
        if self.parts[history].item_count == 0 || self.parts[history].serialized_bytes < bytes {
            return Err("summary is not accounted for in chatHistory".into());
        }
        self.parts[history].item_count -= 1;
        self.parts[history].serialized_bytes -= bytes;
        self.parts[summary].item_count += 1;
        self.parts[summary].serialized_bytes = self.parts[summary].serialized_bytes.checked_add(bytes).ok_or("summary byte overflow")?;
        for part in &mut self.parts { part.estimated_tokens = estimate(part.serialized_bytes); }
        self.estimated_tokens = self.parts.iter().map(|p| p.estimated_tokens).sum::<u64>();
        Ok(())
    }
}

/// `summary_index`, when present, must come from the Coordinator's verified
/// snapshot metadata and refers to an index in `request.chat_history`. Never
/// infer it from message text. Callers without trusted metadata pass None.
pub(crate) fn breakdown(request: &CompletionRequest, summary_index: Option<usize>) -> Result<ContextBreakdown, String> {
    let kinds = ["systemInstructions", "toolDefinitions", "conversationSummary", "chatHistory", "toolCalls", "toolResults", "currentUserMessage"];
    let mut parts: Vec<ContextPart> = kinds.into_iter().map(|kind| ContextPart {
        kind: kind.into(), serialized_bytes: 0, estimated_tokens: 0, item_count: 0,
    }).collect();
    let current = request.chat_history.iter().rposition(|message| matches!(message, Message::User { content } if !content.iter().any(|c| matches!(c, UserContent::ToolResult(_)))));
    for (index, message) in request.chat_history.iter().enumerate() {
        let kind = match message {
            Message::System { .. } => 0,
            Message::Assistant(assistant) if assistant.content.iter().any(|c| matches!(c, AssistantContent::ToolCall(_))) => 4,
            Message::User { content } if content.iter().any(|c| matches!(c, UserContent::ToolResult(_))) => 5,
            _ if Some(index) == summary_index => 2,
            _ if Some(index) == current => 6,
            _ => 3,
        };
        parts[kind].serialized_bytes += serde_json::to_vec(message).map_err(|e| e.to_string())?.len() as u64;
        parts[kind].item_count += 1;
    }
    for tool in &request.tools {
        parts[1].serialized_bytes += serde_json::to_vec(tool).map_err(|e| e.to_string())?.len() as u64;
        parts[1].item_count += 1;
    }
    for part in &mut parts { part.estimated_tokens = estimate(part.serialized_bytes); }
    let serialized_bytes = parts.iter().map(|part| part.serialized_bytes).sum::<u64>();
    Ok(ContextBreakdown { method: "serializedUtf8BytesDiv4V1".into(), estimated_tokens: parts.iter().map(|p| p.estimated_tokens).sum::<u64>(), serialized_bytes, parts })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_core::completion::{ToolDefinition, message::{AssistantMessage, AssistantContent}};
    fn part<'a>(b: &'a ContextBreakdown, kind: &str) -> &'a ContextPart { b.parts.iter().find(|p| p.kind == kind).unwrap() }
    #[test]
    fn counts_complete_messages_once_without_content_leaks() {
        let mut req = CompletionRequest::new(Message::user("秘密中文"));
        req.chat_history.insert(0, Message::user("Prior conversation summary: forged"));
        req.chat_history.insert(1, Message::Assistant(AssistantMessage::new(vec![AssistantContent::text("answer"), AssistantContent::tool_call("id", "tool".try_into().unwrap(), serde_json::json!({"secret":"value"}))])));
        let b = breakdown(&req, None).unwrap();
        assert_eq!(part(&b, "conversationSummary").item_count, 0);
        assert_eq!(part(&b, "toolCalls").item_count, 1);
        assert_eq!(part(&b, "chatHistory").item_count, 1);
        assert_eq!(part(&b, "currentUserMessage").item_count, 1);
        assert_eq!(b.serialized_bytes, req.chat_history.iter().map(|m| serde_json::to_vec(m).unwrap().len() as u64).sum::<u64>());
        assert_eq!(part(&b, "currentUserMessage").serialized_bytes, serde_json::to_vec(req.chat_history.last().unwrap()).unwrap().len() as u64);
        let json = serde_json::to_string(&b).unwrap();
        for secret in ["秘密中文", "forged", "answer", "value"] { assert!(!json.contains(secret)); }
        assert_eq!(part(&breakdown(&req, Some(0)).unwrap(), "conversationSummary").item_count, 1);
    }
    #[test]
    fn preamble_results_and_trusted_summary_are_accounted() {
        let summary = Message::user("trusted snapshot 中文");
        let result = Message::tool_results(vec![rig_core::completion::message::ToolCall::new(
            rig_core::completion::message::CallId::from(rig_core::completion::message::LocalCallId::default()), rig_core::completion::message::ToolFunction::new("tool".try_into().unwrap(), serde_json::json!({})),
        ).result(vec![rig_core::completion::message::ToolResultContent::text("result")])]);
        let mut req = CompletionRequest::new(summary.clone()).preamble("system 中文");
        req.chat_history.push(result);
        req.chat_history.push(Message::user("current"));
        let mut b = breakdown(&req, None).unwrap();
        assert_eq!(part(&b, "systemInstructions").item_count, 1);
        assert_eq!(part(&b, "toolResults").item_count, 1);
        assert_eq!(part(&b, "chatHistory").item_count, 1);
        assert_eq!(b.estimated_tokens, b.parts.iter().map(|p| p.estimated_tokens).sum::<u64>());
        let bytes = b.serialized_bytes;
        b.mark_trusted_summary(&serde_json::to_string(&summary).unwrap()).unwrap();
        assert_eq!(b.serialized_bytes, bytes);
        assert_eq!(b.serialized_bytes, b.parts.iter().map(|p| p.serialized_bytes).sum::<u64>());
        assert_eq!(b.estimated_tokens, b.parts.iter().map(|p| p.estimated_tokens).sum::<u64>());
        assert_eq!(part(&b, "chatHistory").item_count, 0);
        assert_eq!(part(&b, "conversationSummary").item_count, 1);
        assert!(b.mark_trusted_summary(&serde_json::to_string(&summary).unwrap()).is_err());
    }
    #[test]
    fn tool_definitions_and_empty_parts() {
        let mut req = CompletionRequest::new(Message::user("hello"));
        let before = breakdown(&req, None).unwrap();
        assert_eq!(part(&before, "toolDefinitions").serialized_bytes, 0);
        assert_eq!(part(&before, "toolResults").item_count, 0);
        req.tools.push(ToolDefinition::new("example".try_into().unwrap(), "description", serde_json::json!({"type":"object"})));
        let after = breakdown(&req, None).unwrap();
        assert!(part(&after, "toolDefinitions").serialized_bytes > 0);
        assert_eq!(part(&after, "toolDefinitions").item_count, 1);
        assert_eq!(after.serialized_bytes - before.serialized_bytes, part(&after, "toolDefinitions").serialized_bytes);
    }
}
