//! Map each backend's native "agent asks the user" protocol onto the dedicated
//! [`QuestionRequest`] contract (questions are not approvals — REPORT §4.1),
//! and map [`QuestionnaireAnswer`]s back onto that provider's reply shape.
//!
//! Adapters stay thin: they hand a recorded JSON-RPC / ACP / `$events`
//! frame to [`map_inbound`] and write [`map_outbound`] as the reply. No
//! delivery is invented here — the caller is responsible for actually
//! sending the outbound payload on the provider's real channel.
//!
//! The native frame may arrive in one of the shapes actually captured from the
//! providers: a raw forwarded dsh WS item (`{type:"item",value:{type:"waterfall",
//! event,eventId,request}}`), a dsh journal record (`{type:"event",event:{...}}`),
//! a bare `{type:"waterfall",...}` value, or a JSON-RPC request
//! (`{id,method,params}`). [`normalize_frame`] unwraps all of them into one
//! internal shape so correlation extraction happens in exactly one place.

use pharos_api::{
    ApprovalKind, ApprovalRequest, NativeRef, Provider, Question, QuestionAnswerDisposition,
    QuestionInputKind, QuestionIntent, QuestionOption, QuestionOptionDetail, QuestionRequest,
    Transport,
};
use serde_json::{Value, json};

use crate::decision::QuestionnaireAnswer;

/// Providers that have a first-class agent-initiated user-input request
/// in this workspace, plus ones we inspected and documented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionProvider {
    /// Codex app-server JSON-RPC (`item/requestUserInput` and close spellings).
    Codex,
    /// DeepSeek Harness `$events` waterfall `user-questions/request`.
    Dsh,
    /// Antigravity (agy) ACP: `session/elicitation` or MCP-style
    /// `elicitation/create` frames forwarded on the ACP socket.
    AgyAcp,
    /// Cursor Agent **ACP** (`agent acp`): blocking `cursor/ask_question`
    /// (`allowMultiple`, answers by `selectedOptionIds`), `cursor/create_plan`
    /// and `session/request_permission`.
    CursorAcp,
    /// Standard ACP permission requests without vendor extensions.
    Acp,
    /// Cursor Agent **argv** CLI (`agent --print`): no request/reply channel.
    /// See [`cursor_argv_lacks_native_questions`].
    Cursor,
    /// Claude Code `AskUserQuestion` tool (and MCP elicitation). There is
    /// no Claude adapter crate in this workspace; the mapper still
    /// understands the published tool-input shape so a future thin adapter
    /// can reuse it.
    ClaudeCode,
}

impl QuestionProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Dsh => "dsh",
            Self::AgyAcp => "agy",
            Self::CursorAcp => "cursor-acp",
            Self::Acp => "acp",
            Self::Cursor => "cursor",
            Self::ClaudeCode => "claude",
        }
    }

    /// Map a Pharos adapter label (manifest `agentType`) to the provider whose
    /// native question protocol that adapter speaks.
    pub fn from_adapter_label(label: &str) -> Option<Self> {
        if label.trim().to_ascii_lowercase().starts_with("acp:")
            || label.trim().to_ascii_lowercase().starts_with("opencode:")
        {
            return Some(Self::Acp);
        }
        match label.trim().to_ascii_lowercase().as_str() {
            "codex" => Some(Self::Codex),
            "dsh" => Some(Self::Dsh),
            "agy" | "antigravity" => Some(Self::AgyAcp),
            "cursor-acp" | "cursor_acp" => Some(Self::CursorAcp),
            "acp" | "opencode" => Some(Self::Acp),
            "cursor" => Some(Self::Cursor),
            "claude" | "claude-code" | "claudecode" => Some(Self::ClaudeCode),
            _ => None,
        }
    }
}

/// Classification helper mirroring the UI contract: every question in a
/// request is one of the renderable kinds (form == len(questions) > 1).
pub fn question_kinds(request: &QuestionRequest) -> Vec<QuestionInputKind> {
    request.questions.iter().map(Question::input_kind).collect()
}

/// True when the request is a simple multi-question form (pager 1/n).
pub fn is_simple_form(request: &QuestionRequest) -> bool {
    request.questions.len() > 1
}

/// Result of mapping a native inbound frame.
#[derive(Debug, Clone, PartialEq)]
pub struct MappedQuestion {
    pub provider: QuestionProvider,
    pub request: QuestionRequest,
    /// Native method name (for logging and outbound dispatch).
    pub native_method: String,
}

impl MappedQuestion {
    /// JSON-RPC / ACP request id the provider expects the answer on.
    pub fn native_id(&self) -> Option<&Value> {
        self.request.native.native_id.as_ref()
    }
}

/// Normalize every real frame shape the adapters have captured into one
/// internal `{id, method|event, params|payload, clientId}` shape.
///
/// Recognized shapes (all evidenced in the real dsh captures or the provider
/// schemas):
/// - raw forwarded WS item: `{type:"item", value:{type:"waterfall", event,
///   eventId, agentId, request, clientId?}}`
/// - dsh journal record: `{type:"event", event:{type, eventId?, data, ...}}`
/// - bare waterfall value: `{type:"waterfall", event, eventId, request, ...}`
/// - JSON-RPC request: `{jsonrpc, id, method, params}`
pub fn normalize_frame(message: &Value) -> Value {
    // Journal record wrapping the actual event.
    if message.get("type").and_then(Value::as_str) == Some("event")
        && let Some(event) = message.get("event").filter(|value| value.is_object())
    {
        return normalize_waterfall(event, message);
    }
    // Raw forwarded event stream item (dsh `$events` / remote.mux).
    if message.get("type").and_then(Value::as_str) == Some("item")
        && let Some(value) = message.get("value").filter(|value| value.is_object())
        && value.get("type").and_then(Value::as_str) == Some("waterfall")
    {
        return normalize_waterfall(value, message);
    }
    // Bare waterfall value.
    if message.get("type").and_then(Value::as_str) == Some("waterfall") {
        return normalize_waterfall(message, message);
    }
    // Claude Code CLI/SDK control request:
    // {type:"control_request", request_id, request:{subtype:"can_use_tool",
    //  tool_name:"AskUserQuestion", input:{questions}}} — the real wire behind
    // canUseTool (REPORT §3.2).
    if message.get("type").and_then(Value::as_str) == Some("control_request")
        && let Some(request) = message.get("request").filter(|value| value.is_object())
    {
        let subtype = request
            .get("subtype")
            .and_then(Value::as_str)
            .unwrap_or("control_request");
        let tool_name = request.get("tool_name").and_then(Value::as_str);
        let method = match tool_name {
            Some(tool) => format!("can_use_tool:{tool}"),
            None => subtype.to_owned(),
        };
        return json!({
            "id": message.get("request_id").cloned().unwrap_or(Value::Null),
            "method": method,
            "name": tool_name,
            "subtype": subtype,
            "payload": request.clone(),
        });
    }
    message.clone()
}

fn normalize_waterfall(value: &Value, envelope: &Value) -> Value {
    let event = value
        .get("event")
        .and_then(Value::as_str)
        .or_else(|| value.get("type").and_then(Value::as_str))
        .unwrap_or("");
    let event_id = value
        .get("eventId")
        .or_else(|| value.get("id"))
        .cloned()
        .or_else(|| envelope.get("eventId").cloned());
    let mut payload = value
        .get("request")
        .or_else(|| value.get("data"))
        .or_else(|| value.get("payload"))
        .cloned()
        .unwrap_or_else(|| Value::Object(Default::default()));
    let call_id = value
        .get("callId")
        .or_else(|| payload.get("callId"))
        .cloned();
    let client_id = find_client_id(value)
        .or_else(|| find_client_id(envelope))
        .or_else(|| find_client_id(&payload));
    let agent_id = value.get("agentId").cloned();
    if let Value::Object(map) = &mut payload {
        if let Some(event_id) = event_id.clone() {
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
    json!({
        "id": event_id,
        "event": event,
        "payload": payload,
    })
}

/// Find the dsh event-stream `clientId` wherever it is actually carried.
///
/// The authoritative source is the `$events` stream `ready` frame
/// (`{type:"ready", clientId, host}`); adapters that only see journal records
/// can also see it at record/envelope/context level. Never fabricate it.
pub fn find_client_id(value: &Value) -> Option<Value> {
    let candidates = [
        value.get("clientId"),
        value.get("remoteClientId"),
        value.get("answerClientId"),
        value.pointer("/context/clientId"),
        value.pointer("/value/clientId"),
        value.pointer("/value/context/clientId"),
        value.pointer("/event/clientId"),
        value.pointer("/payload/clientId"),
        value.pointer("/request/clientId"),
    ];
    candidates.into_iter().flatten().find_map(|value| {
        value
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .map(|value| Value::String(value.to_owned()))
    })
}

fn find_event_id(value: &Value) -> Option<Value> {
    [
        value.get("eventId"),
        value.pointer("/event/eventId"),
        value.pointer("/value/eventId"),
        value.pointer("/payload/eventId"),
        value.get("id"),
    ]
    .into_iter()
    .flatten()
    .find(|value| !value.is_null())
    .cloned()
}

fn find_call_id(value: &Value) -> Option<Value> {
    [
        value.pointer("/payload/callId"),
        value.pointer("/request/callId"),
        value.get("callId"),
        value.pointer("/event/callId"),
    ]
    .into_iter()
    .flatten()
    .find(|value| !value.is_null())
    .cloned()
}

fn provider_native(provider: QuestionProvider) -> (Provider, Transport) {
    match provider {
        QuestionProvider::Codex => (Provider::Codex, Transport::JsonRpcStdio),
        QuestionProvider::Dsh => (Provider::Dsh, Transport::EventWaterfall),
        QuestionProvider::AgyAcp => (Provider::Antigravity, Transport::AcpStdio),
        QuestionProvider::CursorAcp => (Provider::CursorAcp, Transport::AcpStdio),
        QuestionProvider::Acp => (Provider::Acp, Transport::AcpStdio),
        QuestionProvider::Cursor => (Provider::CursorCli, Transport::Argv),
        QuestionProvider::ClaudeCode => (Provider::ClaudeCode, Transport::ToolCallback),
    }
}

/// Build the exact native correlation for an inbound frame from the paths the
/// provider actually uses (REPORT §4.10 item 5 / §4.7.3).
pub fn native_ref_for(provider: QuestionProvider, message: &Value, method: &str) -> NativeRef {
    let (native_provider, transport) = provider_native(provider);
    let mut native = NativeRef::new(native_provider, transport, method);
    let params = params_of(message);
    native.native_id = native_id_of(message);
    native.session_id = params
        .get("sessionId")
        .or_else(|| message.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    native.thread_id = params
        .get("threadId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    native.turn_id = params
        .get("turnId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    native.item_id = params
        .get("itemId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    native.call_id = find_call_id(message)
        .and_then(|value| value.as_str().map(str::to_owned))
        .or_else(|| {
            params
                .get("callId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    native.event_id = find_event_id(message).map(|value| match value {
        Value::String(s) => s,
        other => other.to_string(),
    });
    native.client_id = find_client_id(message).map(|value| match value {
        Value::String(s) => s,
        other => other.to_string(),
    });
    native.option_id = params
        .pointer("/outcome/optionId")
        .or_else(|| params.get("optionId"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    native
}

/// Detect the provider from a raw frame and map it, if it is a user-input
/// request. Permission-only frames (`requestApproval`,
/// `session/request_permission`) return `None` — those stay on the
/// tool-permission path.
pub fn map_inbound(
    provider: QuestionProvider,
    message: &Value,
    session_id: &str,
) -> Option<MappedQuestion> {
    let normalized = normalize_frame(message);
    match provider {
        QuestionProvider::Codex => map_codex(&normalized, session_id),
        QuestionProvider::Dsh => map_dsh(&normalized, session_id),
        // Antigravity's ACP question frame is not verified: it is gated off so
        // no live outbound path is invented (permission approvals remain).
        QuestionProvider::AgyAcp => None,
        QuestionProvider::Acp => map_acp_elicitation(&normalized, session_id),
        QuestionProvider::ClaudeCode => map_claude(&normalized, session_id),
        QuestionProvider::CursorAcp => map_cursor_acp(&normalized, session_id),
        QuestionProvider::Cursor => None,
    }
}

/// Explicit alias used by the web session layer: questions are their own family.
pub fn map_question_inbound(
    provider: QuestionProvider,
    message: &Value,
    session_id: &str,
) -> Option<MappedQuestion> {
    map_inbound(provider, message, session_id)
}

/// Map a native provider *permission* frame onto the tool-permission contract.
/// Question frames are handled by [`map_inbound`]; this is what lets the inline
/// approval card show the real provider approval (not a fabricated one).
///
/// Real dsh permission frames arrive in the same envelopes as questions (a
/// forwarded WS `item`/bare `waterfall` carrying `request`, or a journal
/// `event`), so they are normalized exactly like questions before correlation
/// and payload extraction. Claude's `control_request` is left alone here: its
/// `can_use_tool` frame is the question path, not a tool-permission frame.
pub fn map_approval_inbound(
    provider: QuestionProvider,
    message: &Value,
    session_id: &str,
) -> Option<ApprovalRequest> {
    let normalized = normalize_frame(message);
    let message = if message.get("type").and_then(Value::as_str) == Some("control_request") {
        message
    } else {
        &normalized
    };
    let method = method_of(message);
    let params = params_of(message);
    let tool_name = params
        .get("toolName")
        .or_else(|| params.get("tool_name"))
        .or_else(|| message.get("toolName"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| method.to_owned());
    let explanation = params
        .get("reason")
        .or_else(|| params.get("displayReason"))
        .or_else(|| params.get("display"))
        .or_else(|| params.get("explanation"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let is_approval = match provider {
        QuestionProvider::Codex => look_like(method, &["requestapproval"]),
        QuestionProvider::Dsh => look_like(method, &["approval/request", "approval/asked"]),
        QuestionProvider::AgyAcp => look_like(method, &["request_permission"]),
        QuestionProvider::ClaudeCode => look_like(method, &["permission", "can_use_tool"]),
        QuestionProvider::CursorAcp => look_like(
            method,
            &["request_permission", "create_plan", "create/plan"],
        ),
        QuestionProvider::Acp => look_like(method, &["session/request_permission"]),
        QuestionProvider::Cursor => false,
    };
    if !is_approval {
        return None;
    }
    let mut available_choices = match provider {
        QuestionProvider::CursorAcp | QuestionProvider::Acp => vec![
            "allowedOnce".to_owned(),
            "allowedAlways".to_owned(),
            "rejected".to_owned(),
            "cancelled".to_owned(),
        ],
        _ => vec!["allowedOnce".to_owned(), "rejected".to_owned()],
    };
    if matches!(
        provider,
        QuestionProvider::CursorAcp | QuestionProvider::Acp
    ) && look_like(method, &["session/request_permission"])
        && let Some(options) = params.get("options").and_then(Value::as_array)
    {
        available_choices.clear();
        for (kind, decision) in [
            ("allow_once", "allowedOnce"),
            ("allow_always", "allowedAlways"),
            ("reject_once", "rejected"),
        ] {
            if options
                .iter()
                .any(|option| option.get("kind").and_then(Value::as_str) == Some(kind))
            {
                available_choices.push(decision.to_owned());
            }
        }
        available_choices.push("cancelled".to_owned());
    }
    if let Some(options) = params.get("options").and_then(Value::as_array) {
        let has_cancel = options.iter().any(|option| {
            option
                .get("optionId")
                .or_else(|| option.get("kind"))
                .and_then(Value::as_str)
                .is_some_and(|id| id.contains("cancel") || id.contains("reject"))
        });
        if has_cancel
            && matches!(
                provider,
                QuestionProvider::AgyAcp | QuestionProvider::CursorAcp | QuestionProvider::Acp
            )
            && !available_choices.iter().any(|choice| choice == "cancelled")
        {
            // ACP permission options are provider-defined; `cancelled` stays
            // available when the frame advertises a reject/cancel option.
            available_choices.push("cancelled".to_owned());
        }
    }
    Some(ApprovalRequest {
        approval_id: approval_id(message, "approval"),
        session_id: session_id.to_owned(),
        native: native_ref_for(provider, message, method),
        kind: ApprovalKind::ToolPermission {
            tool_name,
            params: params.clone(),
            explanation,
        },
        available_choices: Some(available_choices),
    })
}

/// Build a provider-native permission reply body. The caller wraps/sends it on
/// the real channel. Cursor has no reply channel (argv adapter).
pub fn map_approval_outbound(
    provider: QuestionProvider,
    native_id: Option<&Value>,
    accepted: bool,
    cancelled: bool,
) -> Value {
    let with_id = |result: Value| match native_id {
        Some(id) => json!({ "id": id, "result": result }),
        None => result,
    };
    match provider {
        // Codex app-server: {decision: "accept"|"decline"}.
        QuestionProvider::Codex => with_id(if accepted {
            json!({ "decision": "accept" })
        } else {
            json!({ "decision": "decline" })
        }),
        // dsh approval waterfall outcome vocabulary.
        QuestionProvider::Dsh => {
            let outcome = if accepted {
                "allowed-once"
            } else if cancelled {
                "cancelled"
            } else {
                "rejected"
            };
            json!(outcome)
        }
        // ACP permission reply.
        QuestionProvider::AgyAcp => with_id(if accepted {
            json!({ "action": "accept" })
        } else {
            json!({ "action": "decline" })
        }),
        // Cursor ACP permission outcome: selected option id / cancelled.
        QuestionProvider::CursorAcp | QuestionProvider::Acp => with_id(if cancelled {
            json!({ "outcome": "cancelled" })
        } else {
            json!({
                "outcome": "selected",
                "optionId": if accepted { "allow-once" } else { "reject-once" },
            })
        }),
        // Claude Code tool permission callback.
        QuestionProvider::ClaudeCode => json!({
            "behavior": if accepted { "allow" } else { "deny" },
        }),
        QuestionProvider::Cursor => json!({
            "error": "cursor agent CLI has no native approval reply channel"
        }),
    }
}

/// Auto-detect among the providers that have a native frame.
pub fn map_inbound_auto(message: &Value, session_id: &str) -> Option<MappedQuestion> {
    for provider in [
        QuestionProvider::Codex,
        QuestionProvider::Dsh,
        QuestionProvider::AgyAcp,
        QuestionProvider::ClaudeCode,
    ] {
        if let Some(mapped) = map_inbound(provider, message, session_id) {
            return Some(mapped);
        }
    }
    None
}

/// Build the provider-native reply body for a set of answers.
/// The caller wraps this in its JSON-RPC / `$events/result` / ACP response
/// and sends it on the real channel. Questions are their own family: this never
/// produces an approval `decision` envelope.
pub fn map_outbound(
    provider: QuestionProvider,
    native: &NativeRef,
    questions: &[Question],
    answers: &[QuestionnaireAnswer],
    disposition: QuestionAnswerDisposition,
) -> Value {
    let native_id = native.native_id.as_ref();
    match provider {
        QuestionProvider::Codex => outbound_codex(native_id, answers, disposition),
        QuestionProvider::Dsh => outbound_dsh(native_id, answers, disposition),
        // Not shipped: Antigravity question replies are unverified.
        QuestionProvider::AgyAcp => json!({
            "error": "antigravity question elicitation is unverified and not shipped"
        }),
        QuestionProvider::Acp => {
            outbound_acp_elicitation(native_id, questions, answers, disposition)
        }
        QuestionProvider::ClaudeCode => outbound_claude(native_id, questions, answers, disposition),
        QuestionProvider::CursorAcp => outbound_cursor(native_id, questions, answers, disposition),
        QuestionProvider::Cursor => json!({
            "error": "cursor argv adapter has no native question reply channel"
        }),
    }
}

/// Evidence (file-level) that the **argv** Cursor adapter in this workspace has
/// no agent-initiated user-input request. This is a *transport* limitation, not
/// a provider limitation: Cursor **ACP** has `cursor/ask_question` and is
/// mapped via [`QuestionProvider::CursorAcp`].
pub fn cursor_argv_lacks_native_questions() -> &'static str {
    "pharos-adapter-cursor/src/cli.rs and cursor.rs spawn `agent --print --mode ask` (or yolo) and read stdout; there is no stdin request channel or JSON-RPC id, so the argv transport cannot deliver or answer an agent question. Cursor ACP (agent acp) does expose cursor/ask_question."
}

fn method_of(message: &Value) -> &str {
    message
        .get("method")
        .or_else(|| message.get("event"))
        .or_else(|| message.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn params_of(message: &Value) -> &Value {
    message
        .get("params")
        .or_else(|| message.get("payload"))
        .or_else(|| message.get("data"))
        .unwrap_or(message)
}

fn native_id_of(message: &Value) -> Option<Value> {
    message
        .get("id")
        .cloned()
        .or_else(|| message.get("callId").cloned())
        .or_else(|| params_of(message).get("callId").cloned())
}

fn approval_id(message: &Value, fallback: &str) -> String {
    native_id_of(message)
        .map(|id| match id {
            Value::String(s) => s,
            other => other.to_string(),
        })
        .unwrap_or_else(|| fallback.to_string())
}

fn look_like(method: &str, needles: &[&str]) -> bool {
    let lower = method.to_ascii_lowercase();
    needles
        .iter()
        .any(|n| lower.contains(&n.to_ascii_lowercase()))
}

fn parse_questions(raw: &Value) -> Vec<QuestionOption> {
    let list = raw
        .as_array()
        .cloned()
        .or_else(|| raw.get("questions").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    list.into_iter()
        .enumerate()
        .map(|(index, item)| parse_question(&item, index))
        .collect()
}

fn parse_question(item: &Value, index: usize) -> QuestionOption {
    let id = item
        .get("id")
        .or_else(|| item.get("questionId"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("q{index}"));
    let question = item
        .get("question")
        .or_else(|| item.get("header"))
        .or_else(|| item.get("prompt"))
        .or_else(|| item.get("title"))
        .or_else(|| item.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let options = parse_option_labels(
        item.get("options")
            .or_else(|| item.get("choices"))
            .or_else(|| item.get("items")),
    );
    let is_multi = item
        .get("isMultiSelect")
        .or_else(|| item.get("multiSelect"))
        .or_else(|| item.get("multiple"))
        .or_else(|| item.get("multi"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let allows = item
        .get("allowsFreeText")
        .or_else(|| item.get("allowFreeText"))
        .or_else(|| item.get("freeText"))
        .and_then(Value::as_bool)
        .or({
            // Optionless questions are free-text by nature.
            if options.is_empty() { Some(true) } else { None }
        });
    let secret = item
        .get("isSecret")
        .or_else(|| item.get("secret"))
        .or_else(|| item.get("password"))
        .and_then(Value::as_bool);
    let header = item
        .get("header")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let detail = item
        .get("detail")
        .or_else(|| item.get("plan"))
        .or_else(|| item.get("description"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    QuestionOption {
        id,
        question,
        header,
        detail,
        options,
        is_multi_select: is_multi,
        allows_free_text: allows,
        is_secret: secret,
        ..Default::default()
    }
}

fn parse_option_labels(raw: Option<&Value>) -> Vec<String> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    match raw {
        Value::Array(items) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(s) => Some(s.clone()),
                Value::Object(map) => map
                    .get("label")
                    .or_else(|| map.get("value"))
                    .or_else(|| map.get("id"))
                    .or_else(|| map.get("title"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                _ => None,
            })
            .collect(),
        Value::String(s) => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// Enforce provider capabilities on inbound questions: only Codex can express
/// `isSecret`; only providers with a multi-select field can express it. This
/// prevents a generic `questions` payload from inventing controls.
fn sanitize_questions(
    mut questions: Vec<QuestionOption>,
    secret_allowed: bool,
    multi_allowed: bool,
) -> Vec<QuestionOption> {
    for question in &mut questions {
        if !secret_allowed {
            question.is_secret = None;
        }
        if !multi_allowed {
            question.is_multi_select = false;
        }
    }
    questions
}

fn wrap(
    provider: QuestionProvider,
    message: &Value,
    session_id: &str,
    intent: &str,
    questions: Vec<QuestionOption>,
    method: &str,
) -> Option<MappedQuestion> {
    if questions.is_empty() {
        return None;
    }
    let native = native_ref_for(provider, message, method);
    let request_id = native
        .correlation_string()
        .unwrap_or_else(|| format!("{}:{}", intent, native_ordinal(message)));
    let params = params_of(message);
    let is_blocking = params
        .get("isBlocking")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| {
            // dsh timed questions: `wait.timed` releases the model before the
            // human answers, so the request is non-blocking by construction.
            !params
                .pointer("/wait/timed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        });
    let timeout_ms = params
        .get("timeoutMs")
        .or_else(|| params.get("autoResolutionMs"))
        .or_else(|| params.pointer("/wait/timeoutMs"))
        .and_then(Value::as_u64);
    Some(MappedQuestion {
        provider,
        native_method: method.to_owned(),
        request: QuestionRequest {
            request_id,
            session_id: session_id.to_owned(),
            scope: None,
            native,
            intent: QuestionIntent::parse(intent),
            title: params
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned),
            questions: questions.iter().map(Question::from).collect(),
            is_blocking,
            timeout_ms,
            created_at_ms: time::OffsetDateTime::now_utc().unix_timestamp() * 1000,
            extensions: Default::default(),
        },
    })
}

fn native_ordinal(message: &Value) -> String {
    native_id_of(message)
        .map(|id| match id {
            Value::String(s) => s,
            other => other.to_string(),
        })
        .unwrap_or_else(|| "0".into())
}

/// Codex app-server: `item/requestUserInput` (and `*requestUserInput*`).
/// Questions live under `params.questions` (or `params.items` / a single
/// `params.prompt`). This is distinct from `item/*/requestApproval`, which
/// stays a tool-permission.
fn map_codex(message: &Value, session_id: &str) -> Option<MappedQuestion> {
    let method = method_of(message);
    if !look_like(method, &["requestuserinput", "request_user_input"]) {
        return None;
    }
    let params = params_of(message);
    let raw = params
        .get("questions")
        .or_else(|| params.get("items"))
        .cloned()
        .unwrap_or_else(|| {
            if params.get("prompt").is_some() || params.get("question").is_some() {
                json!([params])
            } else {
                Value::Null
            }
        });
    let questions = sanitize_questions(parse_questions(&raw), true, false);
    wrap(
        QuestionProvider::Codex,
        message,
        session_id,
        "requestUserInput",
        questions,
        method,
    )
}

/// DSH Host waterfall: event name `user-questions/request` (see
/// `packages/client/ui-user-questions`, dsh-v0.2.2-rc.1). The payload's
/// `questions` is an array of `{id, question, options, multiSelect}` and the
/// waterfall is answered with `{answers:[{id,selected,custom?}]}` (or
/// `{cancelled:true}` when dismissed).
fn map_dsh(message: &Value, session_id: &str) -> Option<MappedQuestion> {
    let method = method_of(message);
    let event = message
        .get("event")
        .and_then(Value::as_str)
        .unwrap_or(method);
    let distinguishable = look_like(
        event,
        &[
            "user-questions/request",
            "user-questions",
            "userquestions",
            "ask_user_question",
            "askuserquestion",
        ],
    ) || look_like(method, &["user-questions/request", "ask_user_question"]);
    if !distinguishable {
        return None;
    }
    let params = params_of(message);
    let raw = params
        .get("questions")
        .cloned()
        .or_else(|| message.get("questions").cloned())
        .unwrap_or(Value::Null);
    let intent = params
        .get("intent")
        .and_then(Value::as_str)
        .unwrap_or("ask_user");
    wrap(
        QuestionProvider::Dsh,
        message,
        session_id,
        intent,
        sanitize_questions(parse_questions(&raw), false, true),
        if event.is_empty() { method } else { event },
    )
}

/// MCP/ACP JSON-Schema form (`requestedSchema.properties`) → questions.
///
/// Form mode must not request secrets (MCP uses URL mode for credentials); the
/// schema `format: password` is therefore mapped to a free-text field, never a
/// secret, and callers sanitize the secret flag off for non-Codex providers.
fn questions_from_json_schema(schema: &Value, fallback_message: &str) -> Vec<QuestionOption> {
    let properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if properties.is_empty() {
        if fallback_message.is_empty() {
            return Vec::new();
        }
        return vec![QuestionOption {
            id: "response".into(),
            question: fallback_message.to_owned(),
            header: None,
            detail: None,
            options: Vec::new(),
            option_details: None,
            is_multi_select: false,
            allows_free_text: Some(true),
            is_secret: None,
        }];
    }
    properties
        .into_iter()
        .map(|(key, prop)| {
            let question = prop
                .get("title")
                .or_else(|| prop.get("description"))
                .and_then(Value::as_str)
                .unwrap_or(&key)
                .to_owned();
            let mut labels = Vec::new();
            let mut details = Vec::new();
            let options_schema = if prop.get("type").and_then(Value::as_str) == Some("array") {
                prop.get("items").unwrap_or(&prop)
            } else {
                &prop
            };
            for (index, option) in options_schema
                .get("enum")
                .or_else(|| options_schema.get("oneOf"))
                .or_else(|| options_schema.get("anyOf"))
                .or_else(|| options_schema.get("x-pharos-options"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .enumerate()
            {
                let (option_id, label, description) = match &option {
                    Value::String(label) => (label.clone(), label.clone(), None),
                    Value::Object(map) => {
                        let label = map
                            .get("const")
                            .or_else(|| map.get("value"))
                            .or_else(|| map.get("title"))
                            .and_then(|value| {
                                value
                                    .as_str()
                                    .map(str::to_owned)
                                    .or_else(|| Some(value.to_string()))
                            })
                            .unwrap_or_else(|| format!("{key}-{index}"));
                        let title = map
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or(&label)
                            .to_owned();
                        (
                            label,
                            title,
                            map.get("description")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                        )
                    }
                    _ => continue,
                };
                labels.push(label.clone());
                details.push(QuestionOptionDetail {
                    id: option_id,
                    label,
                    description,
                });
            }
            if prop.get("type").and_then(Value::as_str) == Some("boolean") {
                let choices: &[(&str, &str)] =
                    if prop.get("x-pharos-external").and_then(Value::as_bool) == Some(true) {
                        &[("true", "I completed this step")]
                    } else {
                        &[("true", "Yes"), ("false", "No")]
                    };
                for &(id, label) in choices {
                    labels.push(label.into());
                    details.push(QuestionOptionDetail {
                        id: id.into(),
                        label: label.into(),
                        description: None,
                    });
                }
            }
            let multi = prop
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind == "array");
            QuestionOption {
                id: key,
                question: if question.is_empty() {
                    fallback_message.to_owned()
                } else {
                    question
                },
                header: None,
                detail: None,
                options: labels,
                option_details: if details.is_empty() {
                    None
                } else {
                    Some(details)
                },
                is_multi_select: multi,
                allows_free_text: Some(
                    prop.get("type").and_then(Value::as_str) != Some("boolean")
                        && (prop.get("x-pharos-allow-custom").and_then(Value::as_bool)
                            == Some(true)
                            || details_len_is_zero(options_schema)),
                ),
                is_secret: None,
            }
        })
        .collect()
}

fn map_acp_elicitation(message: &Value, session_id: &str) -> Option<MappedQuestion> {
    if method_of(message) != "elicitation/create" {
        return None;
    }
    let params = params_of(message);
    if params.get("mode").and_then(Value::as_str) != Some("form") {
        return None;
    }
    let schema = params.get("requestedSchema")?;
    let questions = questions_from_json_schema(
        schema,
        params.get("message").and_then(Value::as_str).unwrap_or(""),
    );
    let mut mapped = wrap(
        QuestionProvider::Acp,
        message,
        session_id,
        "elicitation",
        sanitize_questions(questions, false, true),
        "elicitation/create",
    )?;
    let required = schema.get("required").and_then(Value::as_array);
    for question in &mut mapped.request.questions {
        question.required =
            required.is_some_and(|items| items.iter().any(|id| id.as_str() == Some(&question.id)));
        question.value_schema = schema
            .get("properties")
            .and_then(|properties| properties.get(&question.id))
            .cloned();
    }
    mapped.request.questions.sort_by_key(|question| {
        question
            .value_schema
            .as_ref()
            .and_then(|schema| schema.get("x-pharos-order"))
            .and_then(Value::as_u64)
            .unwrap_or(u64::MAX)
    });
    Some(mapped)
}

fn outbound_acp_elicitation(
    native_id: Option<&Value>,
    questions: &[Question],
    answers: &[QuestionnaireAnswer],
    disposition: QuestionAnswerDisposition,
) -> Value {
    if disposition != QuestionAnswerDisposition::Answered {
        return with_id(native_id, json!({"action": "cancel"}));
    }
    let mut content = serde_json::Map::new();
    for answer in answers {
        let Some(question) = questions.iter().find(|q| q.id == answer.question_id) else {
            continue;
        };
        if let Ok(Some(value)) = crate::question_store::question_answer_value(question, answer) {
            content.insert(question.id.clone(), value);
        }
    }
    if let Ok(active) = crate::question_store::question_activity(questions, answers) {
        for question in questions {
            if active.get(&question.id) != Some(&false)
                && !content.contains_key(&question.id)
                && let Some(schema) = &question.value_schema
                && schema.get("x-pharos-hidden").and_then(Value::as_bool) == Some(true)
                && let Some(default) = schema.get("default")
            {
                content.insert(question.id.clone(), default.clone());
            }
        }
    }
    with_id(native_id, json!({"action": "accept", "content": content}))
}

fn details_len_is_zero(prop: &Value) -> bool {
    prop.get("enum")
        .or_else(|| prop.get("oneOf"))
        .or_else(|| prop.get("anyOf"))
        .and_then(Value::as_array)
        .is_none_or(|options| options.is_empty())
}

/// Claude Code `AskUserQuestion` tool input:
/// `{ questions: [{ question, header, options: [{label, description, preview?}], multiSelect }] }`.
/// Answers are keyed by **question text** and multi-select is a comma-joined
/// string; Claude has no secret flag.
fn map_claude(message: &Value, session_id: &str) -> Option<MappedQuestion> {
    let method = method_of(message);
    let params = params_of(message);
    let input = params.get("input").unwrap_or(params);
    let looks = look_like(
        method,
        &[
            "askuserquestion",
            "ask_user_question",
            "tool_use",
            "can_use_tool",
        ],
    ) || params.get("questions").is_some()
        || input.get("questions").is_some();
    let looks = looks
        && (message.get("name").and_then(Value::as_str) == Some("AskUserQuestion")
            || params.get("name").and_then(Value::as_str) == Some("AskUserQuestion")
            || params.get("tool_name").and_then(Value::as_str) == Some("AskUserQuestion")
            || look_like(method, &["askuser", "claude"]));
    if !looks && message.get("name").and_then(Value::as_str) != Some("AskUserQuestion") {
        // MCP form-mode elicitation surfaced through Claude Code. Form mode
        // must not request secrets (MCP uses URL mode for those).
        if look_like(method, &["elicitation/create", "elicitation"]) {
            let questions = questions_from_json_schema(
                params
                    .get("requestedSchema")
                    .or_else(|| params.get("requested_schema"))
                    .or_else(|| params.get("schema"))
                    .unwrap_or(&Value::Null),
                params.get("message").and_then(Value::as_str).unwrap_or(""),
            );
            return wrap(
                QuestionProvider::ClaudeCode,
                message,
                session_id,
                "elicitation",
                sanitize_questions(questions, false, true),
                method,
            );
        }
        return None;
    }
    // Require an explicit AskUserQuestion marker so auto-detect doesn't
    // steal DSH or Codex frames that also have a `questions` array.
    let named = message.get("name").and_then(Value::as_str) == Some("AskUserQuestion")
        || params.get("name").and_then(Value::as_str) == Some("AskUserQuestion")
        || look_like(method, &["askuserquestion", "ask_user_question"]);
    if !named {
        return None;
    }
    let raw = params
        .get("questions")
        .or_else(|| input.get("questions"))
        .or_else(|| message.get("questions"))
        .cloned()
        .unwrap_or(Value::Null);
    wrap(
        QuestionProvider::ClaudeCode,
        message,
        session_id,
        "AskUserQuestion",
        sanitize_questions(parse_questions(&raw), false, true),
        if method.is_empty() {
            "AskUserQuestion"
        } else {
            method
        },
    )
}

/// Cursor Agent **ACP** blocking question: `cursor/ask_question`.
///
/// `{ callId?, questions:[{ id?, question, options:[{id,label,description?}],
/// allowMultiple? }], allowMultiple? }`. Answers are
/// `{outcome:{outcome:"answered", answers:[{questionId, selectedOptionIds:[id]}]}}`
/// — option **ids**, not labels. `skipped` / `cancelled` are first-class.
fn map_cursor_acp(message: &Value, session_id: &str) -> Option<MappedQuestion> {
    let method = method_of(message);
    if !look_like(method, &["cursor/ask_question", "ask_question"]) {
        return None;
    }
    let params = params_of(message);
    let raw = params
        .get("questions")
        .cloned()
        .unwrap_or_else(|| json!([params]));
    let questions = parse_cursor_questions(&raw, params);
    wrap(
        QuestionProvider::CursorAcp,
        message,
        session_id,
        "cursor/ask_question",
        sanitize_questions(questions, false, true),
        method,
    )
}

fn parse_cursor_questions(raw: &Value, params: &Value) -> Vec<QuestionOption> {
    let list = raw.as_array().cloned().unwrap_or_default();
    let multi_default = params
        .get("allowMultiple")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    list.into_iter()
        .enumerate()
        .map(|(index, item)| {
            let id = item
                .get("id")
                .or_else(|| item.get("questionId"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("q{index}"));
            let question = item
                .get("question")
                .or_else(|| item.get("prompt"))
                .or_else(|| item.get("header"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let multi = item
                .get("allowMultiple")
                .or_else(|| item.get("multiSelect"))
                .and_then(Value::as_bool)
                .unwrap_or(multi_default);
            let mut labels = Vec::new();
            let mut details = Vec::new();
            for (option_index, option) in item
                .get("options")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .enumerate()
            {
                let (option_id, label, description) = match &option {
                    Value::String(label) => (label.clone(), label.clone(), None),
                    Value::Object(map) => {
                        let label = map
                            .get("label")
                            .or_else(|| map.get("title"))
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("option{option_index}"));
                        let option_id = map
                            .get("id")
                            .or_else(|| map.get("optionId"))
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .unwrap_or_else(|| label.clone());
                        let description = map
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        (option_id, label, description)
                    }
                    _ => continue,
                };
                labels.push(label.clone());
                details.push(QuestionOptionDetail {
                    id: option_id,
                    label,
                    description,
                });
            }
            QuestionOption {
                id,
                question,
                header: None,
                detail: None,
                options: labels,
                option_details: if details.is_empty() {
                    None
                } else {
                    Some(details)
                },
                is_multi_select: multi,
                allows_free_text: Some(false),
                is_secret: None,
            }
        })
        .collect()
}

/// Resolve the provider option id for a selected label (Cursor answers by id).
fn option_id_for(question: Option<&Question>, label: &str) -> String {
    question
        .and_then(|question| {
            question
                .options
                .iter()
                .find(|detail| detail.label == label || detail.id == label)
        })
        .map(|detail| detail.id.clone())
        .unwrap_or_else(|| label.to_owned())
}

fn answer_values(answer: &QuestionnaireAnswer) -> Vec<String> {
    let mut values = answer.selected.clone();
    if let Some(text) = answer.text.as_ref().filter(|text| !text.is_empty())
        && !values.iter().any(|value| value == text)
    {
        values.push(text.clone());
    }
    values
}

/// Codex / Claude answer map: `{ "<question-id>": { "answers": ["…"] } }`.
/// The map key *is* the question id; there is no per-answer id field.
/// Codex answer map: `{ "<question-id>": { "answers": ["…"] } }`.
/// The map key *is* the question id; there is no `decision` field and Codex has
/// no multi-select flag.
fn answers_map(answers: &[QuestionnaireAnswer]) -> Value {
    let mut map = serde_json::Map::new();
    for answer in answers {
        map.insert(
            answer.question_id.clone(),
            json!({ "answers": answer_values(answer) }),
        );
    }
    Value::Object(map)
}

/// dsh answer list: `[{ "id", "selected": [...], "custom"? }]`.
fn answers_list(answers: &[QuestionnaireAnswer]) -> Vec<Value> {
    answers
        .iter()
        .map(|answer| {
            let mut obj = json!({
                "id": answer.question_id,
                "selected": answer.selected,
            });
            if let Some(text) = answer.text.as_ref().filter(|text| !text.is_empty()) {
                obj.as_object_mut()
                    .expect("object")
                    .insert("custom".into(), Value::String(text.clone()));
            }
            obj
        })
        .collect()
}

fn with_id(native_id: Option<&Value>, result: Value) -> Value {
    match native_id {
        Some(id) => json!({ "id": id, "result": result }),
        None => result,
    }
}

fn outbound_codex(
    native_id: Option<&Value>,
    answers: &[QuestionnaireAnswer],
    disposition: QuestionAnswerDisposition,
) -> Value {
    // JSON-RPC response to `item/tool/requestUserInput`: `{"answers": {...}}` as
    // the result. No `decision` field — that belongs to the approval family.
    match disposition {
        QuestionAnswerDisposition::Answered => {
            with_id(native_id, json!({ "answers": answers_map(answers) }))
        }
        QuestionAnswerDisposition::Skipped => with_id(native_id, json!({ "answers": {} })),
        QuestionAnswerDisposition::Cancelled | QuestionAnswerDisposition::TimedOut => {
            match native_id {
                Some(id) => json!({
                    "id": id,
                    "error": { "code": -32000, "message": "user dismissed the question" }
                }),
                None => json!({
                    "error": { "code": -32000, "message": "user dismissed the question" }
                }),
            }
        }
    }
}

fn outbound_dsh(
    native_id: Option<&Value>,
    answers: &[QuestionnaireAnswer],
    disposition: QuestionAnswerDisposition,
) -> Value {
    // dsh waterfall / SDK `user-question/ask` result:
    // `{"answers":[{id,selected,custom?}]}` or `{"cancelled":true}`.
    let body = match disposition {
        QuestionAnswerDisposition::Answered => json!({ "answers": answers_list(answers) }),
        QuestionAnswerDisposition::Skipped => json!({ "answers": answers_list(answers) }),
        QuestionAnswerDisposition::Cancelled | QuestionAnswerDisposition::TimedOut => {
            json!({ "cancelled": true })
        }
    };
    with_id(native_id, body)
}

/// Cursor ACP `cursor/ask_question` result: answers reference option ids.
fn outbound_cursor(
    native_id: Option<&Value>,
    questions: &[Question],
    answers: &[QuestionnaireAnswer],
    disposition: QuestionAnswerDisposition,
) -> Value {
    let outcome = match disposition {
        QuestionAnswerDisposition::Answered => {
            let entries: Vec<Value> = answers
                .iter()
                .map(|answer| {
                    let question = questions
                        .iter()
                        .find(|question| question.id == answer.question_id);
                    let selected: Vec<String> = answer
                        .selected
                        .iter()
                        .map(|label| option_id_for(question, label))
                        .collect();
                    json!({
                        "questionId": answer.question_id,
                        "selectedOptionIds": selected,
                    })
                })
                .collect();
            json!({ "outcome": { "outcome": "answered", "answers": entries } })
        }
        QuestionAnswerDisposition::Skipped => json!({ "outcome": { "outcome": "skipped" } }),
        QuestionAnswerDisposition::Cancelled | QuestionAnswerDisposition::TimedOut => {
            json!({ "outcome": { "outcome": "cancelled" } })
        }
    };
    with_id(native_id, outcome)
}

/// Claude `AskUserQuestion` reply: a real `PermissionResult` inside the
/// `canUseTool` / CLI `control_response` envelope (REPORT §3.2 and §4.10 P0 #2).
///
/// - answers are keyed by **question text** (Claude has no question ids);
/// - multi-select is the canonical comma-joined string;
/// - free text/Other goes in the same string;
/// - denying a question batch is a `deny` result, never an approval `decision`.
fn outbound_claude(
    native_id: Option<&Value>,
    questions: &[Question],
    answers: &[QuestionnaireAnswer],
    disposition: QuestionAnswerDisposition,
) -> Value {
    let original_questions: Vec<Value> = questions
        .iter()
        .map(|question| {
            json!({
                "question": question.prompt,
                "header": question.header.clone().unwrap_or_default(),
                "options": question.options.iter().map(|option| json!({
                    "label": option.label,
                    "description": option.description.clone().unwrap_or_default(),
                })).collect::<Vec<_>>(),
                "multiSelect": question.multi_select,
            })
        })
        .collect();
    let body = match disposition {
        QuestionAnswerDisposition::Answered => {
            let mut map = serde_json::Map::new();
            for answer in answers {
                let key = questions
                    .iter()
                    .find(|question| question.id == answer.question_id)
                    .map(|question| question.prompt.clone())
                    .unwrap_or_else(|| answer.question_id.clone());
                map.insert(key, Value::String(answer_values(answer).join(", ")));
            }
            json!({
                "behavior": "allow",
                "updatedInput": {
                    "questions": original_questions,
                    "answers": map,
                },
            })
        }
        QuestionAnswerDisposition::Skipped => json!({
            "behavior": "allow",
            "updatedInput": { "questions": original_questions, "answers": {} },
        }),
        QuestionAnswerDisposition::Cancelled | QuestionAnswerDisposition::TimedOut => json!({
            "behavior": "deny",
            "message": "the user dismissed the question",
            "interrupt": false,
        }),
    };
    with_id(native_id, body)
}

#[cfg(test)]
mod tests {
    use pharos_api::{
        QuestionAnswerDisposition, SECRET_ANSWER_PLACEHOLDER, hitl_capabilities_for,
        redact_question_answers,
    };
    use serde_json::json;

    use super::*;

    fn q_answer(id: &str, selected: &[&str], text: Option<&str>) -> QuestionnaireAnswer {
        QuestionnaireAnswer {
            question_id: id.into(),
            selected: selected.iter().map(|s| (*s).to_string()).collect(),
            text: text.map(str::to_owned),
        }
    }

    fn questions(request: &QuestionRequest) -> &[Question] {
        &request.questions
    }

    #[test]
    fn custom_form_options_accept_and_preserve_free_text() {
        let input = json!({"id":4,"method":"elicitation/create","params":{"mode":"form","requestedSchema":{"type":"object","required":["one","many"],"properties":{
            "one":{"type":"string","x-pharos-allow-custom":true,"x-pharos-options":[{"const":"red","title":"Red"}]},
            "many":{"type":"array","x-pharos-allow-custom":true,"items":{"type":"string","x-pharos-options":[{"const":"a","title":"A"}]}}
        }}}});
        let mapped = map_inbound(QuestionProvider::Acp, &input, "s").unwrap();
        let answers = vec![
            q_answer("one", &[], Some("violet")),
            q_answer("many", &["A"], Some("other")),
        ];
        crate::question_store::validate_question_response(
            &mapped.request.questions,
            QuestionAnswerDisposition::Answered,
            &answers,
        )
        .unwrap();
        let result = map_outbound(
            QuestionProvider::Acp,
            &mapped.request.native,
            &mapped.request.questions,
            &answers,
            QuestionAnswerDisposition::Answered,
        );
        assert_eq!(
            result["result"]["content"],
            json!({"one":"violet","many":["a","other"]})
        );
    }

    #[test]
    fn conditional_and_hidden_fields_follow_provider_rules() {
        let input = json!({"id":5,"method":"elicitation/create","params":{"mode":"form","requestedSchema":{"type":"object","required":["confirm","reason","hidden"],"properties":{
            "reason":{"type":"string","x-pharos-order":2,"x-pharos-when":[{"key":"confirm","op":"eq","value":false}]},
            "hidden":{"type":"string","x-pharos-order":1,"x-pharos-hidden":true,"default":"seed"},
            "confirm":{"type":"boolean","x-pharos-order":0}
        }}}});
        let mapped = map_inbound(QuestionProvider::Acp, &input, "s").unwrap();
        let questions = &mapped.request.questions;
        assert_eq!(
            questions.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(),
            ["confirm", "hidden", "reason"]
        );
        let yes = vec![q_answer("confirm", &["Yes"], None)];
        crate::question_store::validate_question_response(
            questions,
            QuestionAnswerDisposition::Answered,
            &yes,
        )
        .unwrap();
        let result = map_outbound(
            QuestionProvider::Acp,
            &mapped.request.native,
            questions,
            &yes,
            QuestionAnswerDisposition::Answered,
        );
        assert_eq!(
            result["result"]["content"],
            json!({"confirm":true,"hidden":"seed"})
        );
        let no = vec![q_answer("confirm", &["No"], None)];
        assert!(
            crate::question_store::validate_question_response(
                questions,
                QuestionAnswerDisposition::Answered,
                &no
            )
            .is_err()
        );
        let invalid = vec![
            q_answer("confirm", &["Yes"], None),
            q_answer("reason", &[], Some("unexpected")),
        ];
        assert!(
            crate::question_store::validate_question_response(
                questions,
                QuestionAnswerDisposition::Answered,
                &invalid
            )
            .is_err()
        );
        let valid = vec![
            q_answer("confirm", &["No"], None),
            q_answer("reason", &[], Some("needed")),
        ];
        crate::question_store::validate_question_response(
            questions,
            QuestionAnswerDisposition::Answered,
            &valid,
        )
        .unwrap();
    }

    #[test]
    fn acp_form_maps_options_and_returns_native_values() {
        let input = json!({"id": 4, "method":"elicitation/create", "params":{
            "mode":"form", "sessionId":"s", "message":"Choose",
            "requestedSchema":{"type":"object", "required":["q0"], "properties":{
                "q0":{"type":"string", "title":"Colour", "oneOf":[{"const":"r", "title":"Red"},{"const":"b", "title":"Blue"}]},
                "q0_custom":{"type":"string", "title":"Other"},
                "many":{"type":"array", "items":{"type":"string", "anyOf":[{"const":"B","title":"Bee"},{"const":"A","title":"A"}]}}
            }}
        }});
        let mapped = map_inbound(QuestionProvider::Acp, &input, "s").unwrap();
        let q = &mapped.request.questions;
        let colour = q.iter().find(|x| x.id == "q0").unwrap();
        assert!(colour.required);
        assert_eq!(colour.options[0].label, "Red");
        assert_eq!(colour.options[0].id, "r");
        assert!(!q.iter().find(|x| x.id == "q0_custom").unwrap().required);
        assert!(q.iter().find(|x| x.id == "many").unwrap().multi_select);
        let answer = map_outbound(
            QuestionProvider::Acp,
            &mapped.request.native,
            q,
            &[
                q_answer("q0", &["Red"], None),
                q_answer("many", &["Bee"], None),
            ],
            QuestionAnswerDisposition::Answered,
        );
        assert_eq!(
            answer["result"],
            json!({"action":"accept", "content":{"q0":"r", "many":["B"]}})
        );
        let cancel = map_outbound(
            QuestionProvider::Acp,
            &mapped.request.native,
            q,
            &[],
            QuestionAnswerDisposition::Cancelled,
        );
        assert_eq!(cancel["result"], json!({"action":"cancel"}));
    }

    #[test]
    fn acp_typed_forms_enforce_constraints_and_preserve_json_types() {
        let input = json!({"id": 12, "method":"elicitation/create", "params":{
          "mode":"form", "sessionId":"s", "requestedSchema":{"type":"object", "required":["age","enabled","ratio","email","choices"], "properties":{
            "age":{"type":"integer","minimum":18,"maximum":120},
            "enabled":{"type":"boolean"}, "ratio":{"type":"number","minimum":0},
            "email":{"type":"string","format":"email","maxLength":30},
            "choices":{"type":"array","minItems":1,"maxItems":1,"items":{"type":"string","enum":["a","b"]}}
          }}
        }});
        let mapped = map_inbound(QuestionProvider::Acp, &input, "s").unwrap();
        let questions = &mapped.request.questions;
        let answers = vec![
            q_answer("age", &[], Some("42")),
            q_answer("enabled", &["Yes"], None),
            q_answer("ratio", &[], Some("0.5")),
            q_answer("email", &[], Some("a@example.com")),
            q_answer("choices", &["a"], None),
        ];
        crate::question_store::validate_question_response(
            questions,
            QuestionAnswerDisposition::Answered,
            &answers,
        )
        .unwrap();
        let reply = map_outbound(
            QuestionProvider::Acp,
            &mapped.request.native,
            questions,
            &answers,
            QuestionAnswerDisposition::Answered,
        );
        assert_eq!(
            reply["result"]["content"],
            json!({"age":42,"enabled":true,"ratio":0.5,"email":"a@example.com","choices":["a"]})
        );
        for (id, value) in [
            ("age", "17"),
            ("age", "1.5"),
            ("ratio", "NaN"),
            ("email", "not-an-email"),
        ] {
            let mut bad = answers.clone();
            bad.iter_mut()
                .find(|answer| answer.question_id == id)
                .unwrap()
                .text = Some(value.into());
            assert!(
                crate::question_store::validate_question_response(
                    questions,
                    QuestionAnswerDisposition::Answered,
                    &bad
                )
                .is_err(),
                "{id}={value}"
            );
        }
    }

    #[test]
    fn question_kinds_cover_all_renderable_kinds() {
        let request = QuestionRequest {
            request_id: "q1".into(),
            session_id: "s1".into(),
            scope: None,
            native: NativeRef::new(Provider::Codex, Transport::JsonRpcStdio, "x"),
            intent: QuestionIntent::Generic,
            title: None,
            questions: vec![
                Question {
                    options: vec![
                        QuestionOptionDetail {
                            id: "a".into(),
                            label: "a".into(),
                            description: None,
                        },
                        QuestionOptionDetail {
                            id: "b".into(),
                            label: "b".into(),
                            description: None,
                        },
                    ],
                    ..Question::new("one", "Pick one")
                },
                Question {
                    multi_select: true,
                    options: vec![
                        QuestionOptionDetail {
                            id: "x".into(),
                            label: "x".into(),
                            description: None,
                        },
                        QuestionOptionDetail {
                            id: "y".into(),
                            label: "y".into(),
                            description: None,
                        },
                    ],
                    ..Question::new("many", "Pick some")
                },
                Question {
                    allow_free_text: true,
                    ..Question::new("free", "Type")
                },
                Question {
                    secret: true,
                    allow_free_text: true,
                    ..Question::new("secret", "Token")
                },
            ],
            is_blocking: true,
            timeout_ms: None,
            created_at_ms: 1,
            extensions: Default::default(),
        };
        assert_eq!(
            question_kinds(&request),
            vec![
                QuestionInputKind::SingleChoice,
                QuestionInputKind::MultiSelect,
                QuestionInputKind::FreeText,
                QuestionInputKind::Secret,
            ]
        );
        assert!(is_simple_form(&request));
    }

    #[test]
    fn codex_request_user_input_shape_and_no_decision() {
        let frame = json!({
            "id": "rpc-7",
            "method": "item/tool/requestUserInput",
            "params": {
                "questions": [
                    {
                        "id": "style",
                        "header": "Preferred style",
                        "question": "Which implementation style?",
                        "options": [
                            {"label": "Concise", "description": "Short patches"},
                            {"label": "Thorough"}
                        ]
                    },
                    {"id": "notes", "question": "Any other notes?", "isOther": true}
                ]
            }
        });
        let mapped = map_inbound(QuestionProvider::Codex, &frame, "sess-1").expect("mapped");
        assert_eq!(mapped.native_method, "item/tool/requestUserInput");
        assert_eq!(mapped.native_id(), Some(&json!("rpc-7")));
        assert_eq!(mapped.request.native.provider, Provider::Codex);
        assert_eq!(mapped.request.native.transport, Transport::JsonRpcStdio);
        let questions = questions(&mapped.request);
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].options[0].label, "Concise");
        assert_eq!(questions[0].header.as_deref(), Some("Preferred style"));
        // Codex has no multi-select field: never invent one.
        assert!(!questions[0].multi_select);
        assert!(!questions[1].multi_select);
        assert!(questions[1].allow_free_text);

        let outbound = map_outbound(
            QuestionProvider::Codex,
            &mapped.request.native,
            questions,
            &[
                q_answer("style", &["Concise"], None),
                q_answer("notes", &[], Some("keep tests")),
            ],
            QuestionAnswerDisposition::Answered,
        );
        assert_eq!(outbound["id"], "rpc-7");
        assert_eq!(
            outbound["result"]["answers"]["style"]["answers"][0],
            "Concise"
        );
        assert_eq!(
            outbound["result"]["answers"]["notes"]["answers"][0],
            "keep tests"
        );
        // Question replies must not carry the approval `decision` vocabulary.
        assert!(outbound["result"].get("decision").is_none());

        // Permission frames must not be claimed as questions…
        let approval = json!({
            "id": "a1",
            "method": "item/commandExecution/requestApproval",
            "params": {"command": "rm -rf /"}
        });
        assert!(map_inbound(QuestionProvider::Codex, &approval, "s").is_none());
        // …but map to a real approval card with its native correlation.
        let permission =
            map_approval_inbound(QuestionProvider::Codex, &approval, "s").expect("permission");
        assert_eq!(permission.approval_id, "a1");
        assert_eq!(permission.native.provider, Provider::Codex);
        assert_eq!(permission.native.native_id, Some(json!("a1")));
        assert_eq!(
            map_approval_outbound(QuestionProvider::Codex, Some(&json!("a1")), true, false)["result"]
                ["decision"],
            "accept"
        );
        assert_eq!(
            map_approval_outbound(QuestionProvider::Codex, Some(&json!("a1")), false, false)["result"]
                ["decision"],
            "decline"
        );
    }

    #[test]
    fn dsh_user_questions_request_roundtrip() {
        let frame = json!({
            "id": "call-22",
            "event": "user-questions/request",
            "payload": {
                "intent": "plan-review",
                "callId": "call-22",
                "questions": [
                    {"id": "mode", "question": "Choose a mode", "options": ["Fast", "Careful"], "multiSelect": false},
                    {"id": "extras", "question": "Select extras", "options": ["Logs", "Metrics", "Traces"], "multiSelect": true}
                ]
            }
        });
        let mapped = map_inbound(QuestionProvider::Dsh, &frame, "dsh-sess").expect("mapped");
        assert_eq!(mapped.request.intent, QuestionIntent::PlanReview);
        let questions = questions(&mapped.request);
        assert!(questions[1].multi_select);
        assert_eq!(
            question_kinds(&mapped.request),
            vec![
                QuestionInputKind::SingleChoice,
                QuestionInputKind::MultiSelect
            ]
        );
        let outbound = map_outbound(
            QuestionProvider::Dsh,
            &mapped.request.native,
            questions,
            &[
                q_answer("mode", &["Fast"], None),
                q_answer("extras", &["Logs", "Traces"], None),
            ],
            QuestionAnswerDisposition::Answered,
        );
        assert_eq!(outbound["result"]["answers"][0]["id"], "mode");
        assert_eq!(outbound["result"]["answers"][0]["selected"][0], "Fast");
        assert_eq!(
            outbound["result"]["answers"][1]["selected"],
            json!(["Logs", "Traces"])
        );
        assert!(questions.iter().all(|question| !question.secret));

        let custom = map_outbound(
            QuestionProvider::Dsh,
            &mapped.request.native,
            questions,
            &[q_answer("extras", &["Logs"], Some("Breadcrumbs"))],
            QuestionAnswerDisposition::Answered,
        );
        assert_eq!(custom["result"]["answers"][0]["custom"], "Breadcrumbs");
        let skipped = map_outbound(
            QuestionProvider::Dsh,
            &mapped.request.native,
            questions,
            &[],
            QuestionAnswerDisposition::Skipped,
        );
        assert_eq!(skipped["result"]["answers"], json!([]));
        let dismissed = map_outbound(
            QuestionProvider::Dsh,
            &mapped.request.native,
            questions,
            &[],
            QuestionAnswerDisposition::Cancelled,
        );
        assert_eq!(dismissed["result"]["cancelled"], true);

        // dsh approval frame + allowed-once-only vocabulary (no allow-always).
        let approval = json!({
            "event": "approval/request",
            "eventId": "ev-99",
            "payload": {"toolName": "bash", "reason": "install outside workspace", "callId": "call-99"}
        });
        assert!(map_inbound(QuestionProvider::Dsh, &approval, "s").is_none());
        let mapped_approval =
            map_approval_inbound(QuestionProvider::Dsh, &approval, "s").expect("approval");
        assert_eq!(mapped_approval.native.event_id.as_deref(), Some("ev-99"));
        assert_eq!(mapped_approval.native.call_id.as_deref(), Some("call-99"));
        assert_eq!(
            mapped_approval.available_choices.as_deref(),
            Some(&["allowedOnce".to_string(), "rejected".to_string()][..])
        );
        assert_eq!(
            map_approval_outbound(QuestionProvider::Dsh, None, true, false),
            "allowed-once"
        );
        assert_eq!(
            map_approval_outbound(QuestionProvider::Dsh, None, false, false),
            "rejected"
        );
        assert_eq!(
            map_approval_outbound(QuestionProvider::Dsh, None, false, true),
            "cancelled"
        );
    }

    /// The exact real dsh capture shape: a raw forwarded `$events` item whose
    /// waterfall carries `eventId`/`agentId`/`request`, plus the `clientId` from
    /// the stream's opening `ready` frame, which the adapter can merge into the
    /// journal record. No ids are invented.
    #[test]
    fn dsh_real_forwarded_envelope_extracts_correlation() {
        let ready = json!({
            "type": "item",
            "streamId": "ebedfca6",
            "value": {"type": "ready", "clientId": "client-abc", "host": {"home": "/home/box"}}
        });
        let client_id = find_client_id(&ready).expect("ready frame carries clientId");
        assert_eq!(client_id, json!("client-abc"));

        let forwarded = json!({
            "type": "item",
            "streamId": "ebedfca6-41a3-41cc-8e1f-545822d2befc",
            "value": {
                "type": "waterfall",
                "event": "user-questions/request",
                "eventId": "79e47121-02b6-4988-88a0-e61cc7a76379",
                "agentId": "session-a00e0d8d",
                "request": {
                    "questions": [{"id": "api_key", "question": "What value?", "header": "TEST_API_KEY"}]
                }
            }
        });
        let mapped = map_inbound(QuestionProvider::Dsh, &forwarded, "dsh-sess").expect("mapped");
        assert_eq!(
            mapped.request.request_id,
            "79e47121-02b6-4988-88a0-e61cc7a76379"
        );
        assert_eq!(
            mapped.request.native.event_id.as_deref(),
            Some("79e47121-02b6-4988-88a0-e61cc7a76379")
        );
        assert_eq!(mapped.request.native.provider, Provider::Dsh);
        assert_eq!(mapped.request.native.transport, Transport::EventWaterfall);

        // Journal-record shape with the adapter-merged clientId.
        let journal = json!({
            "type": "event",
            "event": {
                "type": "user-questions/request",
                "eventId": "79e47121-02b6-4988-88a0-e61cc7a76379",
                "data": {"callId": "call_a6d9", "questions": [{"id": "q", "question": "Q?"}]}
            },
            "clientId": client_id
        });
        let mapped = map_inbound(QuestionProvider::Dsh, &journal, "dsh-sess").expect("mapped");
        assert_eq!(
            mapped.request.native.client_id.as_deref(),
            Some("client-abc")
        );
        assert_eq!(mapped.request.native.call_id.as_deref(), Some("call_a6d9"));
    }

    #[test]
    fn dsh_mixed_form_is_a_simple_form() {
        let frame = json!({
            "event": "user-questions/request",
            "payload": {
                "callId": "call_form",
                "questions": [
                    {"id": "api_key", "header": "TEST_API_KEY", "question": "API token"},
                    {"id": "config_format", "question": "Format?", "options": ["json (Recommended)", "toml"]},
                    {"id": "features", "question": "Features?", "options": ["greeting", "timestamp"], "multiSelect": true}
                ]
            }
        });
        let mapped = map_inbound(QuestionProvider::Dsh, &frame, "s").expect("mapped");
        assert!(is_simple_form(&mapped.request));
        assert_eq!(
            question_kinds(&mapped.request),
            vec![
                QuestionInputKind::FreeText,
                QuestionInputKind::SingleChoice,
                QuestionInputKind::MultiSelect
            ]
        );
        assert!(questions(&mapped.request).iter().all(|q| !q.is_secret()));
    }

    #[test]
    fn agy_question_elicitation_is_gated_not_shipped() {
        let frame = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "session/elicitation",
            "params": {
                "message": "Where should the report go?",
                "requestedSchema": {"type": "object", "properties": {"path": {"title": "Report path", "type": "string"}}}
            }
        });
        assert!(map_inbound(QuestionProvider::AgyAcp, &frame, "agy-1").is_none());
        let outbound = map_outbound(
            QuestionProvider::AgyAcp,
            &NativeRef::new(
                Provider::Antigravity,
                Transport::AcpStdio,
                "session/elicitation",
            ),
            &[],
            &[],
            QuestionAnswerDisposition::Answered,
        );
        assert!(outbound.get("error").is_some());

        let permission = json!({
            "id": 4,
            "method": "session/request_permission",
            "params": {"toolName": "shell", "options": [{"optionId": "allow-once"}, {"optionId": "reject-once"}]}
        });
        assert!(map_inbound(QuestionProvider::AgyAcp, &permission, "agy-1").is_none());
        let approval =
            map_approval_inbound(QuestionProvider::AgyAcp, &permission, "agy-1").expect("approval");
        assert!(matches!(approval.kind, ApprovalKind::ToolPermission { .. }));
        assert_eq!(approval.native.native_id, Some(json!(4)));
        assert_eq!(
            map_approval_outbound(QuestionProvider::AgyAcp, Some(&json!(4)), true, false)["result"]
                ["action"],
            "accept"
        );
        let caps = hitl_capabilities_for("agy").expect("caps");
        assert!(!caps.questions.single);
        assert!(caps.approvals.allow_once);
    }

    #[test]
    fn claude_control_request_maps_to_permission_result() {
        // The real CLI/SDK wire (REPORT §3.2), not a hypothetical `name` frame.
        let frame = json!({
            "type": "control_request",
            "request_id": "req_01",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "AskUserQuestion",
                "input": {
                    "questions": [
                        {
                            "question": "Which API?",
                            "header": "API",
                            "options": [
                                {"label": "REST", "description": "HTTP"},
                                {"label": "gRPC"}
                            ],
                            "multiSelect": false
                        },
                        {
                            "question": "Which transports?",
                            "header": "Transports",
                            "options": [{"label": "http"}, {"label": "ws"}],
                            "multiSelect": true
                        }
                    ]
                },
                "tool_use_id": "toolu_01"
            }
        });
        let mapped = map_inbound(QuestionProvider::ClaudeCode, &frame, "claude-s")
            .expect("control_request maps");
        assert_eq!(mapped.request.request_id, "req_01");
        assert_eq!(mapped.request.native.provider, Provider::ClaudeCode);
        assert_eq!(mapped.request.native.native_id, Some(json!("req_01")));
        let questions = questions(&mapped.request);
        assert!(questions[1].multi_select);
        assert!(questions.iter().all(|question| !question.secret));
        let outbound = map_outbound(
            QuestionProvider::ClaudeCode,
            &mapped.request.native,
            questions,
            &[
                q_answer(questions[0].id.as_str(), &["REST"], None),
                q_answer(questions[1].id.as_str(), &["http", "ws"], None),
            ],
            QuestionAnswerDisposition::Answered,
        );
        // A real PermissionResult, keyed by question text, comma-joined.
        assert_eq!(outbound["result"]["behavior"], "allow");
        assert_eq!(
            outbound["result"]["updatedInput"]["answers"]["Which API?"],
            "REST"
        );
        assert_eq!(
            outbound["result"]["updatedInput"]["answers"]["Which transports?"],
            "http, ws"
        );
        let denied = map_outbound(
            QuestionProvider::ClaudeCode,
            &mapped.request.native,
            questions,
            &[],
            QuestionAnswerDisposition::Cancelled,
        );
        assert_eq!(denied["result"]["behavior"], "deny");
        assert!(denied["result"].get("decision").is_none());
    }

    #[test]
    fn cursor_acp_ask_question_uses_option_ids() {
        let frame = json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "cursor/ask_question",
            "params": {
                "callId": "call-cursor-1",
                "questions": [{
                    "question": "Which database?",
                    "allowMultiple": true,
                    "options": [
                        {"id": "opt-sqlite", "label": "SQLite", "description": "local"},
                        {"id": "opt-postgres", "label": "Postgres"}
                    ]
                }]
            }
        });
        let mapped = map_inbound(QuestionProvider::CursorAcp, &frame, "cursor-s").expect("mapped");
        let questions = questions(&mapped.request);
        assert!(questions[0].multi_select);
        let details = &questions[0].options;
        assert_eq!(details[0].id, "opt-sqlite");
        assert_eq!(details[0].description.as_deref(), Some("local"));
        let outbound = map_outbound(
            QuestionProvider::CursorAcp,
            &mapped.request.native,
            questions,
            &[q_answer(&questions[0].id, &["SQLite", "Postgres"], None)],
            QuestionAnswerDisposition::Answered,
        );
        assert_eq!(outbound["result"]["outcome"]["outcome"], "answered");
        assert_eq!(
            outbound["result"]["outcome"]["answers"][0]["selectedOptionIds"],
            json!(["opt-sqlite", "opt-postgres"])
        );
        let skipped = map_outbound(
            QuestionProvider::CursorAcp,
            &mapped.request.native,
            questions,
            &[],
            QuestionAnswerDisposition::Skipped,
        );
        assert_eq!(skipped["result"]["outcome"]["outcome"], "skipped");
        let cancelled = map_outbound(
            QuestionProvider::CursorAcp,
            &mapped.request.native,
            questions,
            &[],
            QuestionAnswerDisposition::Cancelled,
        );
        assert_eq!(cancelled["result"]["outcome"]["outcome"], "cancelled");
    }

    #[test]
    fn cursor_acp_permission_and_plan_are_approvals() {
        let permission = json!({
            "jsonrpc": "2.0",
            "id": 31,
            "method": "session/request_permission",
            "params": {"toolName": "bash", "options": [
                {"optionId": "allow-once"}, {"optionId": "allow-always"}, {"optionId": "reject-once"}
            ]}
        });
        assert!(map_inbound(QuestionProvider::CursorAcp, &permission, "c").is_none());
        let mapped =
            map_approval_inbound(QuestionProvider::CursorAcp, &permission, "c").expect("approval");
        assert!(matches!(mapped.kind, ApprovalKind::ToolPermission { .. }));
        assert_eq!(
            map_approval_outbound(QuestionProvider::CursorAcp, Some(&json!(31)), true, false)["result"]
                ["optionId"],
            "allow-once"
        );
        assert_eq!(
            map_approval_outbound(QuestionProvider::CursorAcp, Some(&json!(31)), false, true)["result"]
                ["outcome"],
            "cancelled"
        );

        let plan = json!({
            "jsonrpc": "2.0",
            "id": 32,
            "method": "cursor/create_plan",
            "params": {"plan": "# Plan\n1. do the thing"}
        });
        assert!(map_inbound(QuestionProvider::CursorAcp, &plan, "c").is_none());
        let mapped_plan =
            map_approval_inbound(QuestionProvider::CursorAcp, &plan, "c").expect("plan approval");
        assert!(matches!(
            mapped_plan.kind,
            ApprovalKind::ToolPermission { .. }
        ));
    }

    #[test]
    fn secret_question_is_codex_only_and_redactable() {
        let frame = json!({
            "id": "rpc-secret",
            "method": "item/tool/requestUserInput",
            "params": {
                "questions": [{
                    "id": "api_key",
                    "question": "Paste the API token",
                    "isSecret": true,
                    "isOther": true
                }]
            }
        });
        let mapped = map_inbound(QuestionProvider::Codex, &frame, "s").expect("mapped");
        let questions = questions(&mapped.request);
        assert_eq!(questions[0].input_kind(), QuestionInputKind::Secret);

        let outbound = map_outbound(
            QuestionProvider::Codex,
            &mapped.request.native,
            questions,
            &[q_answer("api_key", &[], Some("dummy-test-token"))],
            QuestionAnswerDisposition::Answered,
        );
        assert_eq!(
            outbound["result"]["answers"]["api_key"]["answers"][0],
            "dummy-test-token"
        );

        let redacted = redact_question_answers(
            questions,
            &[q_answer("api_key", &[], Some("dummy-test-token"))],
        );
        assert!(redacted[0].selected.is_empty());
        assert_eq!(redacted[0].text.as_deref(), Some(SECRET_ANSWER_PLACEHOLDER));
        assert!(
            !serde_json::to_string(&redacted)
                .expect("json")
                .contains("dummy-test-token")
        );

        let caps = hitl_capabilities_for("codex").expect("caps");
        assert!(caps.questions.secret);
        assert!(!caps.questions.multi);
        assert!(
            !hitl_capabilities_for("dsh")
                .expect("dsh caps")
                .questions
                .secret
        );
    }

    #[test]
    fn cursor_argv_transport_has_no_question_channel() {
        let frame = json!({
            "method": "item/tool/requestUserInput",
            "params": {"questions": [{"id": "q", "question": "Hi", "options": ["A"]}]}
        });
        assert!(map_inbound(QuestionProvider::Cursor, &frame, "c").is_none());
        assert!(map_approval_inbound(QuestionProvider::Cursor, &frame, "c").is_none());
        let reply = map_outbound(
            QuestionProvider::Cursor,
            &NativeRef::new(Provider::CursorCli, Transport::Argv, "argv"),
            &[],
            &[],
            QuestionAnswerDisposition::Answered,
        );
        assert!(reply.get("error").is_some());
        // ACP is a different transport and IS supported.
        assert!(
            map_inbound(
                QuestionProvider::CursorAcp,
                &json!({
                    "id": 1, "method": "cursor/ask_question",
                    "params": {"questions": [{"question": "Q", "options": [{"id": "a", "label": "A"}]}]}
                }),
                "c"
            )
            .is_some()
        );
    }

    #[test]
    fn auto_detect_does_not_cross_claim() {
        let dsh = json!({
            "event": "user-questions/request",
            "payload": {"questions": [{"id": "m", "question": "Mode", "options": ["A"]}]}
        });
        assert_eq!(
            map_inbound_auto(&dsh, "s").expect("dsh").provider,
            QuestionProvider::Dsh
        );

        let codex = json!({
            "id": 1,
            "method": "item/tool/requestUserInput",
            "params": {"questions": [{"id": "m", "question": "Mode", "options": ["A"]}]}
        });
        assert_eq!(
            map_inbound_auto(&codex, "s").expect("codex").provider,
            QuestionProvider::Codex
        );

        let claude = json!({
            "type": "control_request",
            "request_id": "req_1",
            "request": {"subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": {"questions": [{"question": "Which?", "options": [{"label": "A"}]}]}}
        });
        assert_eq!(
            map_inbound_auto(&claude, "s").expect("claude").provider,
            QuestionProvider::ClaudeCode
        );
    }

    #[test]
    fn adapter_labels_map_to_providers() {
        for (label, provider) in [
            ("codex", QuestionProvider::Codex),
            ("DSH", QuestionProvider::Dsh),
            ("antigravity", QuestionProvider::AgyAcp),
            ("cursor", QuestionProvider::Cursor),
            ("cursor-acp", QuestionProvider::CursorAcp),
            ("claude", QuestionProvider::ClaudeCode),
        ] {
            assert_eq!(QuestionProvider::from_adapter_label(label), Some(provider));
        }
        assert_eq!(QuestionProvider::from_adapter_label("unknown"), None);
    }
}
