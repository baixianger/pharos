//! Rig wire types are persisted verbatim. Only a completed assistant turn is
//! eligible for execution; partial stream fragments are never accepted here.
use super::{Call, Turn};
use rig_core::completion::message::{AssistantMessage, Message, ToolCall, ToolResultContent};

/// Only these bounded fields may cross the model error boundary. Provider
/// error reports also contain raw bodies, headers and URLs; never format them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderDiagnostic {
    pub kind: &'static str,
    pub http_status: Option<u16>,
    pub has_provider_response: bool,
}
impl ProviderDiagnostic {
    pub fn from_error(error: &rig_core::error::ProviderError) -> Self {
        Self {
            kind: error.kind().code(),
            http_status: error.provider_response_status().map(|s| s.as_u16()),
            has_provider_response: error.provider_response().is_some(),
        }
    }
    pub fn encode(&self) -> String {
        format!(
            "provider_failure kind={} status={} has_response={}",
            self.kind,
            self.http_status
                .map_or_else(|| "none".to_owned(), |s| s.to_string()),
            self.has_provider_response
        )
    }
    /// Parse only canonical, explicitly allowed diagnostics; never echo input.
    pub fn parse(input: &str) -> Option<Self> {
        let mut fields = input.split(' ');
        if fields.next()? != "provider_failure" {
            return None;
        }
        let kind = match fields.next()?.strip_prefix("kind=")? {
            "http" => "http",
            "json" => "json",
            "url" => "url",
            "request" => "request",
            "response" => "response",
            "provider" => "provider",
            "provider_response" => "provider_response",
            "tool" => "tool",
            "memory_backend" => "memory_backend",
            "memory_policy" => "memory_policy",
            "internal" => "internal",
            "cancelled" => "cancelled",
            "timeout" => "timeout",
            "bus_closed" => "bus_closed",
            "handler_unavailable" => "handler_unavailable",
            "divergence" => "divergence",
            "denied" => "denied",
            "other" => "other",
            _ => return None,
        };
        let status = fields.next()?.strip_prefix("status=")?;
        let http_status = if status == "none" {
            None
        } else {
            let v = status.parse::<u16>().ok()?;
            if !(100..=999).contains(&v) || v.to_string() != status {
                return None;
            }
            Some(v)
        };
        let has_provider_response = match fields.next()?.strip_prefix("has_response=")? {
            "true" => true,
            "false" => false,
            _ => return None,
        };
        if fields.next().is_some() || (http_status.is_some() && !has_provider_response) {
            return None;
        }
        Some(Self {
            kind,
            http_status,
            has_provider_response,
        })
    }
}
pub fn user_message(text: &str) -> Result<String, String> {
    serde_json::to_string(&Message::user(text)).map_err(|e| e.to_string())
}
pub fn assistant_message(text: &str) -> Result<String, String> {
    let assistant = rig_core::completion::message::AssistantMessage::new(vec![
        rig_core::completion::message::AssistantContent::text(text),
    ]);
    serde_json::to_string(&Message::Assistant(assistant)).map_err(|e| e.to_string())
}
pub fn completed_turn(message: AssistantMessage) -> Result<Turn, String> {
    if message.stop.as_ref().is_some_and(|s| s.is_failure()) {
        return Err("failed or aborted turn".into());
    }
    let mut calls = Vec::new();
    for call in message.tool_calls() {
        if call.function.invalid_arguments.is_some() {
            return Err("invalid tool arguments".into());
        }
        calls.push(Call {
            id: serde_json::to_string(&call.id).map_err(|e| e.to_string())?,
            name: call.function.name.as_str().to_owned(),
            arguments: serde_json::to_string(&call.function.arguments)
                .map_err(|e| e.to_string())?,
        });
    }
    Ok(Turn {
        message: serde_json::to_string(&Message::Assistant(message)).map_err(|e| e.to_string())?,
        calls,
    })
}
/// Extract only explicit assistant answer blocks, never reasoning or provider metadata.
pub fn visible_text(message: &str) -> Result<String, String> {
    let Message::Assistant(assistant) =
        serde_json::from_str(message).map_err(|e| format!("assistant: {e}"))?
    else {
        return Err("expected assistant".into());
    };
    let text = assistant
        .content
        .into_iter()
        .filter_map(|part| match part {
            rig_core::completion::message::AssistantContent::Text(t) => Some(t.text),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("");
    if text.is_empty() || text.len() > 65536 {
        return Err("empty or oversized answer".into());
    }
    Ok(text)
}
pub fn validate(turn: &Turn) -> Result<(), String> {
    let msg: Message = serde_json::from_str(&turn.message).map_err(|e| e.to_string())?;
    let Message::Assistant(assistant) = msg else {
        return Err("expected assistant message".into());
    };
    if completed_turn(assistant)?.calls != turn.calls {
        return Err("tool call mismatch".into());
    }
    Ok(())
}
pub fn result_message(call: &Call, receipt: &str) -> Result<String, String> {
    let id = serde_json::from_str(&call.id).map_err(|e| format!("invalid call id: {e}"))?;
    let name = call
        .name
        .clone()
        .try_into()
        .map_err(|e| format!("invalid tool name: {e}"))?;
    let arguments =
        serde_json::from_str(&call.arguments).map_err(|e| format!("invalid arguments: {e}"))?;
    let tool = ToolCall::new(
        id,
        rig_core::completion::message::ToolFunction::new(name, arguments),
    );
    let message = Message::tool_results(vec![tool.result(vec![ToolResultContent::text(receipt)])]);
    serde_json::to_string(&message).map_err(|e| e.to_string())
}

fn emit_public_text(item: rig_core::streaming::Item<rig_core::streaming::StreamEvent>, sink: &Option<super::TextSink>) {
    if let rig_core::streaming::Item::Event(rig_core::streaming::StreamEvent::Text { text, .. }) = item {
        if let Some(sink) = sink { sink(&text); }
    }
}

/// Production one-completion adapter. Construct its Rig model and allowed tool
/// definitions at the trusted composition boundary. This never enables Rig's
/// automatic tool loop; Pharos journals and authorizes every returned call.
pub struct RigModelPort {
    pub model: rig_core::DynModel<rig_core::operation::Completion>,
    pub tools: Vec<rig_core::completion::ToolDefinition>,
    pub instructions: String,
    pub max_tokens: u64,
    pub timeout: std::time::Duration,
}
impl super::ModelPort for RigModelPort {
    fn turn(&mut self, _scope: &super::Scope, history: &[String]) -> Result<Turn, String> {
        self.turn_with_cancel(history, None).map(|(turn, _)| turn)
    }
}
/// A shutdown-aware adapter. Setting the flag causes the in-flight model
/// future to be dropped; cancellation never produces a completed turn.
pub struct CancellableRigModelPort {
    pub inner: RigModelPort,
    pub cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl super::ModelPort for CancellableRigModelPort {
    fn turn(&mut self, _scope: &super::Scope, history: &[String]) -> Result<Turn, String> {
        self.inner
            .turn_with_cancel(history, Some(self.cancelled.clone()))
            .map(|(turn, _)| turn)
    }
}
impl RigModelPort {
    pub fn turn_with_cancel(
        &mut self,
        history: &[String],
        cancelled: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    ) -> Result<(Turn, super::ModelUsage), String> {
        self.turn_with_text_sink(history, cancelled, None)
    }

    pub fn turn_with_text_sink(
        &mut self, history: &[String], cancelled: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>, sink: Option<super::TextSink>,
    ) -> Result<(Turn, super::ModelUsage), String> {
        if cancelled
            .as_ref()
            .is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire))
        {
            return Err("model cancelled".into());
        }
        let messages: Vec<Message> = history
            .iter()
            .map(|s| serde_json::from_str(s).map_err(|e| format!("history: {e}")))
            .collect::<Result<_, _>>()?;
        // Rig converts prior calls and results into prose when a request has no
        // tools. Refuse to silently lose the paired protocol history.
        for message in &messages {
            if let Message::Assistant(assistant) = message {
                for call in assistant.tool_calls() {
                    if !self
                        .tools
                        .iter()
                        .any(|tool| tool.name == call.function.name)
                    {
                        return Err("history tool is not available in this request".into());
                    }
                }
            }
        }
        let first = messages.first().cloned().ok_or("empty history")?;
        let mut request = rig_core::completion::CompletionRequest::new(first)
            .preamble(self.instructions.clone())
            .tools(self.tools.clone());
        request.chat_history.extend(messages.into_iter().skip(1));
        request.max_tokens = Some(self.max_tokens);
        let request_context = super::context::breakdown(&request, None)?;
        let model = self.model.clone();
        let future = async move {
            use futures_util::StreamExt;
            if sink.is_none() { return model.call(request).await; }
            let mut stream = model.stream(request)?;
            while let Some(item) = stream.next().await {
                let item = item?;
                emit_public_text(item, &sink);
            }
            stream.finish().await
        };
        let timeout = self.timeout;
        // A dedicated runtime avoids nesting a runtime when called from a server
        // executor. A timeout is a failed turn, never a completed tool call.
        let (turn, usage) = std::thread::spawn(move || -> Result<(Turn, super::ModelUsage), String> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            let response = runtime.block_on(async {
                let cancellation = async move {
                    match cancelled {
                        Some(flag) => loop {
                            if flag.load(std::sync::atomic::Ordering::Acquire) { break; }
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        },
                        None => std::future::pending::<()>().await,
                    }
                };
                tokio::select! {
                    result = tokio::time::timeout(timeout, future) => result.map_err(|_| "model timeout".to_owned())?.map_err(|e| ProviderDiagnostic::from_error(&e).encode()),
                    _ = cancellation => Err("model cancelled".to_owned()),
                }
            })?;
            let usage = super::ModelUsage {
                input_tokens: response.usage.input_tokens,
                output_tokens: response.usage.output_tokens,
                total_tokens: response.usage.total_tokens.or_else(|| {
                    response.usage.input_tokens.zip(response.usage.output_tokens)
                        .and_then(|(input, output)| input.checked_add(output))
                }),
                context_window: None,
                model_id: None,
                context_window_source: None,
                request_context: Some(request_context),
            };
            let Message::Assistant(message) = response.message().ok_or("empty model response")?
            else {
                return Err("unexpected model response".into());
            };
            Ok((completed_turn(message)?, usage))
        })
        .join()
        .map_err(|_| "model worker panicked".to_owned())??;
        if turn.calls.iter().any(|call| {
            !self
                .tools
                .iter()
                .any(|tool| tool.name.as_str() == call.name)
        }) {
            return Err("model requested an undeclared tool".into());
        }
        Ok((turn, usage))
    }
}

#[cfg(test)]
mod desktop_receipt_tests {
    use super::*;
    use rig_core::completion::message::AssistantContent;

    #[test]
    fn large_desktop_receipt_survives_tool_message_serialization() {
        let turn = completed_turn(AssistantMessage::new(vec![AssistantContent::tool_call(
            "desktop-call",
            "operate_desktop".try_into().unwrap(),
            serde_json::json!({"nodeId":"n","grantId":"g","command":"snapshot","args":[]}),
        )]))
        .unwrap();
        let call = &turn.calls[0];
        let receipt = serde_json::json!({"stdout":"x".repeat(256 * 1024)}).to_string();
        let message = result_message(call, &receipt).unwrap();
        let parsed: Message = serde_json::from_str(&message).unwrap();
        assert_eq!(serde_json::to_string(&parsed).unwrap(), message);
        assert!(message.contains(&"x".repeat(256 * 1024)));
    }
}

#[cfg(test)]
mod stream_projection_tests {
    use super::*;
    #[test]
    fn reasoning_and_tool_arguments_are_never_emitted() {
        let output = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let captured = output.clone();
        let sink: Option<super::super::TextSink> = Some(std::sync::Arc::new(move |text| captured.lock().unwrap().push_str(text)));
        for item in [
            serde_json::json!({"item":"event","value":{"event":"text","part":0,"text":"visible"}}),
            serde_json::json!({"item":"event","value":{"event":"reasoning","part":1,"text":"hidden"}}),
            serde_json::json!({"item":"event","value":{"event":"arguments","part":2,"json":"secret"}}),
        ] { emit_public_text(serde_json::from_value(item).unwrap(), &sink); }
        assert_eq!(&*output.lock().unwrap(), "visible");
    }
}
