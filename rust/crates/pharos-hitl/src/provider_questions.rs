//! Map each backend's native "agent asks the user" protocol onto Pharos's
//! shared [`ApprovalKind::StructuredQuestionnaire`] contract, and map
//! [`QuestionnaireAnswer`]s back onto that provider's reply shape.
//!
//! Adapters stay thin: they hand a recorded JSON-RPC / ACP / `$events`
//! frame to [`map_inbound`] and write [`map_outbound`] as the reply. No
//! delivery is invented here — the caller is responsible for actually
//! sending the outbound payload on the provider's real channel.

use pharos_api::{
    ApprovalDecision, ApprovalKind, ApprovalRequest, QuestionAnswerDisposition, QuestionInputKind,
    QuestionOption, QuestionOptionDetail,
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
            Self::Cursor => "cursor",
            Self::ClaudeCode => "claude",
        }
    }

    /// Map a Pharos adapter label (manifest `agentType`) to the provider whose
    /// native question protocol that adapter speaks.
    pub fn from_adapter_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "codex" => Some(Self::Codex),
            "dsh" => Some(Self::Dsh),
            "agy" | "antigravity" => Some(Self::AgyAcp),
            "cursor-acp" | "cursor_acp" => Some(Self::CursorAcp),
            "cursor" => Some(Self::Cursor),
            "claude" | "claude-code" | "claudecode" => Some(Self::ClaudeCode),
            _ => None,
        }
    }
}

/// Classification helper mirroring the UI contract: every question in a
/// request is one of the five renderable kinds (form == len(questions) > 1).
pub fn question_kinds(request: &ApprovalRequest) -> Vec<QuestionInputKind> {
    match &request.kind {
        ApprovalKind::StructuredQuestionnaire { questions, .. } => {
            questions.iter().map(QuestionOption::input_kind).collect()
        }
        ApprovalKind::ToolPermission { .. } => Vec::new(),
    }
}

/// True when the request is a simple multi-question form (pager 1/n).
pub fn is_simple_form(request: &ApprovalRequest) -> bool {
    matches!(
        &request.kind,
        ApprovalKind::StructuredQuestionnaire { questions, .. } if questions.len() > 1
    )
}

/// Result of mapping a native inbound frame.
#[derive(Debug, Clone, PartialEq)]
pub struct MappedQuestion {
    pub provider: QuestionProvider,
    pub request: ApprovalRequest,
    /// JSON-RPC / ACP request id, when the provider expects the answer
    /// to reuse it.
    pub native_id: Option<Value>,
    /// Native method name (for logging and outbound dispatch).
    pub native_method: String,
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
    match provider {
        QuestionProvider::Codex => map_codex(message, session_id),
        QuestionProvider::Dsh => map_dsh(message, session_id),
        // Antigravity's ACP question frame is not verified: it is gated off so
        // no live outbound path is invented (permission approvals remain).
        QuestionProvider::AgyAcp => None,
        QuestionProvider::ClaudeCode => map_claude(message, session_id),
        QuestionProvider::CursorAcp => map_cursor_acp(message, session_id),
        QuestionProvider::Cursor => None,
    }
}

/// Map a native provider *permission* frame onto the tool-permission contract.
/// Question frames are handled by [`map_inbound`]; this is what lets the inline
/// approval card show the real provider approval (not a fabricated one).
pub fn map_approval_inbound(
    provider: QuestionProvider,
    message: &Value,
    session_id: &str,
) -> Option<ApprovalRequest> {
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
        QuestionProvider::Cursor => false,
    };
    if !is_approval {
        return None;
    }
    let mut available_choices = match provider {
        QuestionProvider::CursorAcp => vec![
            "allowedOnce".to_owned(),
            "allowedAlways".to_owned(),
            "rejected".to_owned(),
            "cancelled".to_owned(),
        ],
        _ => vec!["allowedOnce".to_owned(), "rejected".to_owned()],
    };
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
                QuestionProvider::AgyAcp | QuestionProvider::CursorAcp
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
            json!({ "outcome": outcome })
        }
        // ACP permission reply.
        QuestionProvider::AgyAcp => with_id(if accepted {
            json!({ "action": "accept" })
        } else {
            json!({ "action": "decline" })
        }),
        // Cursor ACP permission outcome: selected option id / cancelled.
        QuestionProvider::CursorAcp => with_id(
            native_id,
            if cancelled {
                json!({ "outcome": "cancelled" })
            } else {
                json!({
                    "outcome": "selected",
                    "optionId": if accepted { "allow-once" } else { "reject-once" },
                })
            },
        ),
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

/// Build the provider-native reply body for a set of questionnaire answers.
/// The caller wraps this in its JSON-RPC / `$events/result` / ACP response
/// and sends it on the real channel.
pub fn map_outbound(
    provider: QuestionProvider,
    native_id: Option<&Value>,
    questions: &[QuestionOption],
    answers: &[QuestionnaireAnswer],
    disposition: QuestionAnswerDisposition,
) -> Value {
    match provider {
        QuestionProvider::Codex => outbound_codex(native_id, answers, disposition),
        QuestionProvider::Dsh => outbound_dsh(native_id, answers, disposition),
        // Not shipped: Antigravity question replies are unverified.
        QuestionProvider::AgyAcp => json!({
            "error": "antigravity question elicitation is unverified and not shipped"
        }),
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
        .and_then(|id| match id {
            Value::String(s) => Some(s),
            other => Some(other.to_string()),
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
        .or_else(|| {
            // Optionless questions are free-text by nature.
            if options.is_empty() { Some(true) } else { None }
        });
    let secret = item
        .get("isSecret")
        .or_else(|| item.get("secret"))
        .or_else(|| item.get("password"))
        .and_then(Value::as_bool);
    QuestionOption {
        id,
        question,
        options,
        is_multi_select: is_multi,
        allows_free_text: allows,
        is_secret: secret,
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
    Some(MappedQuestion {
        provider,
        native_id: native_id_of(message),
        native_method: method.to_owned(),
        request: ApprovalRequest {
            approval_id: approval_id(message, &format!("{intent}-question")),
            session_id: session_id.to_owned(),
            kind: ApprovalKind::StructuredQuestionnaire {
                intent: intent.to_owned(),
                questions,
            },
            // Questions are not approvals: skip/cancel are first-class outcomes.
            available_choices: Some(vec![
                "allowedOnce".into(),
                "skipped".into(),
                "cancelled".into(),
            ]),
        },
    })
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
            for (index, option) in prop
                .get("enum")
                .or_else(|| prop.get("oneOf"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .enumerate()
            {
                let (option_id, label) = match &option {
                    Value::String(label) => (format!("{key}-{index}"), label.clone()),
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
                        (label.clone(), label)
                    }
                    _ => continue,
                };
                labels.push(label.clone());
                details.push(QuestionOptionDetail {
                    id: option_id,
                    label,
                    description: None,
                });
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
                options: labels,
                option_details: if details.is_empty() {
                    None
                } else {
                    Some(details)
                },
                is_multi_select: multi,
                allows_free_text: Some(details_len_is_zero(&prop)),
                is_secret: None,
            }
        })
        .collect()
}

fn details_len_is_zero(prop: &Value) -> bool {
    prop.get("enum")
        .or_else(|| prop.get("oneOf"))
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
    let looks = look_like(
        method,
        &["askuserquestion", "ask_user_question", "tool_use"],
    ) || params.get("questions").is_some()
        && (message.get("name").and_then(Value::as_str) == Some("AskUserQuestion")
            || params.get("name").and_then(Value::as_str) == Some("AskUserQuestion")
            || look_like(method, &["askuser", "claude"]));
    if !looks && message.get("name").and_then(Value::as_str) != Some("AskUserQuestion") {
        // MCP form-mode elicitation surfaced through Claude Code. Form mode
        // must not request secrets (MCP uses URL mode for those).
        if look_like(method, &["elicitation/create"]) {
            let questions = questions_from_json_schema(
                params
                    .get("requestedSchema")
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
fn option_id_for(question: Option<&QuestionOption>, label: &str) -> String {
    question
        .and_then(|question| question.option_details.as_ref())
        .and_then(|details| {
            details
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
    questions: &[QuestionOption],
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

/// Claude `AskUserQuestion` tool output: answers keyed by **question text**,
/// multi-select as one comma-joined string. Claude has no secret flag.
fn outbound_claude(
    native_id: Option<&Value>,
    questions: &[QuestionOption],
    answers: &[QuestionnaireAnswer],
    disposition: QuestionAnswerDisposition,
) -> Value {
    let body = match disposition {
        QuestionAnswerDisposition::Answered => {
            let mut map = serde_json::Map::new();
            for answer in answers {
                let key = questions
                    .iter()
                    .find(|question| question.id == answer.question_id)
                    .map(|question| question.question.clone())
                    .unwrap_or_else(|| answer.question_id.clone());
                map.insert(key, Value::String(answer_values(answer).join(", ")));
            }
            json!({ "answers": map })
        }
        QuestionAnswerDisposition::Skipped => json!({ "answers": {} }),
        QuestionAnswerDisposition::Cancelled | QuestionAnswerDisposition::TimedOut => {
            json!({ "error": "rejected" })
        }
    };
    with_id(native_id, body)
}

#[cfg(test)]
mod tests {
    use pharos_api::{
        ApprovalDecision, QuestionAnswerDisposition, SECRET_ANSWER_PLACEHOLDER,
        hitl_capabilities_for, redact_questionnaire_answers,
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

    fn questionnaire(request: &ApprovalRequest) -> &[QuestionOption] {
        let ApprovalKind::StructuredQuestionnaire { questions, .. } = &request.kind else {
            panic!("expected questionnaire, got {:?}", request.kind);
        };
        questions
    }

    #[test]
    fn question_kinds_cover_all_five_renderable_kinds() {
        let request = ApprovalRequest {
            approval_id: "a1".into(),
            session_id: "s1".into(),
            kind: ApprovalKind::StructuredQuestionnaire {
                intent: "form".into(),
                questions: vec![
                    QuestionOption {
                        id: "one".into(),
                        question: "Pick one".into(),
                        options: vec!["a".into(), "b".into()],
                        is_multi_select: false,
                        ..Default::default()
                    },
                    QuestionOption {
                        id: "many".into(),
                        question: "Pick some".into(),
                        options: vec!["x".into(), "y".into()],
                        is_multi_select: true,
                        ..Default::default()
                    },
                    QuestionOption {
                        id: "free".into(),
                        question: "Type".into(),
                        options: vec![],
                        is_multi_select: false,
                        allows_free_text: Some(true),
                        ..Default::default()
                    },
                    QuestionOption {
                        id: "secret".into(),
                        question: "Token".into(),
                        options: vec![],
                        is_multi_select: false,
                        allows_free_text: Some(true),
                        is_secret: Some(true),
                        ..Default::default()
                    },
                ],
            },
            available_choices: Some(vec!["allowedOnce".into(), "rejected".into()]),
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
                    {
                        "id": "notes",
                        "question": "Any other notes?",
                        "isOther": true
                    }
                ]
            }
        });
        let mapped = map_inbound(QuestionProvider::Codex, &frame, "sess-1").expect("mapped");
        assert_eq!(mapped.native_method, "item/tool/requestUserInput");
        assert_eq!(mapped.native_id, Some(json!("rpc-7")));
        let questions = questionnaire(&mapped.request);
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].options, vec!["Concise", "Thorough"]);
        // Codex has no multi-select field: never invent one.
        assert!(!questions[0].is_multi_select);
        assert!(!questions[1].is_multi_select);

        let outbound = map_outbound(
            QuestionProvider::Codex,
            mapped.native_id.as_ref(),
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
        // …but map to a real approval card and {decision: accept|decline} reply.
        let permission =
            map_approval_inbound(QuestionProvider::Codex, &approval, "s").expect("permission");
        assert_eq!(permission.approval_id, "a1");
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
                    {
                        "id": "mode",
                        "question": "Choose a mode",
                        "options": ["Fast", "Careful"],
                        "multiSelect": false
                    },
                    {
                        "id": "extras",
                        "question": "Select extras",
                        "options": ["Logs", "Metrics", "Traces"],
                        "multiSelect": true
                    }
                ]
            }
        });
        let mapped = map_inbound(QuestionProvider::Dsh, &frame, "dsh-sess").expect("mapped");
        let questions = questionnaire(&mapped.request);
        assert!(questions[1].is_multi_select);
        assert_eq!(
            question_kinds(&mapped.request),
            vec![
                QuestionInputKind::SingleChoice,
                QuestionInputKind::MultiSelect
            ]
        );
        let outbound = map_outbound(
            QuestionProvider::Dsh,
            mapped.native_id.as_ref(),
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
        // dsh has no secret flag: a provider payload must not invent one.
        assert!(
            questions
                .iter()
                .all(|question| question.is_secret.is_none())
        );

        let custom = map_outbound(
            QuestionProvider::Dsh,
            None,
            questions,
            &[q_answer("extras", &["Logs"], Some("Breadcrumbs"))],
            QuestionAnswerDisposition::Answered,
        );
        assert_eq!(custom["answers"][0]["custom"], "Breadcrumbs");
        let skipped = map_outbound(
            QuestionProvider::Dsh,
            None,
            questions,
            &[],
            QuestionAnswerDisposition::Skipped,
        );
        assert_eq!(skipped["answers"], json!([]));
        let dismissed = map_outbound(
            QuestionProvider::Dsh,
            None,
            questions,
            &[],
            QuestionAnswerDisposition::Cancelled,
        );
        assert_eq!(dismissed["cancelled"], true);

        // dsh approval frame + allowed-once-only vocabulary (no allow-always).
        let approval = json!({
            "event": "approval/request",
            "payload": {
                "toolName": "bash",
                "reason": "install outside workspace",
                "callId": "call-99"
            }
        });
        assert!(map_inbound(QuestionProvider::Dsh, &approval, "s").is_none());
        let mapped_approval =
            map_approval_inbound(QuestionProvider::Dsh, &approval, "s").expect("approval");
        assert_eq!(
            mapped_approval.available_choices.as_deref(),
            Some(&["allowedOnce".to_string(), "rejected".to_string()][..])
        );
        assert_eq!(
            map_approval_outbound(QuestionProvider::Dsh, None, true, false)["outcome"],
            "allowed-once"
        );
        assert_eq!(
            map_approval_outbound(QuestionProvider::Dsh, None, false, false)["outcome"],
            "rejected"
        );
        assert_eq!(
            map_approval_outbound(QuestionProvider::Dsh, None, false, true)["outcome"],
            "cancelled"
        );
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
        // dsh does not expose a secret flag; the free-text field is plain text.
        assert!(
            questionnaire(&mapped.request)
                .iter()
                .all(|q| !q.is_secret())
        );
    }

    #[test]
    fn agy_question_elicitation_is_gated_not_shipped() {
        // Antigravity's ACP question/elicitation frame has no captured live
        // frame: it must not claim support (no inbound card, no outbound reply).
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
            Some(&json!(3)),
            &[],
            &[],
            QuestionAnswerDisposition::Answered,
        );
        assert!(outbound.get("error").is_some());

        // ACP permission is evidenced and stays a real approval card.
        let permission = json!({
            "id": 4,
            "method": "session/request_permission",
            "params": {"toolName": "shell", "options": [{"optionId": "allow-once"}, {"optionId": "reject-once"}]}
        });
        assert!(map_inbound(QuestionProvider::AgyAcp, &permission, "agy-1").is_none());
        let approval =
            map_approval_inbound(QuestionProvider::AgyAcp, &permission, "agy-1").expect("approval");
        assert!(matches!(approval.kind, ApprovalKind::ToolPermission { .. }));
        assert_eq!(
            map_approval_outbound(QuestionProvider::AgyAcp, Some(&json!(4)), true, false)["result"]
                ["action"],
            "accept"
        );
        // No capability flags claim agy questions.
        let caps = hitl_capabilities_for("agy").expect("caps");
        assert!(!caps.questions.single);
        assert!(caps.approvals.allow_once);
    }

    #[test]
    fn claude_ask_user_question_answers_keyed_by_question_text() {
        let frame = json!({
            "id": "toolu_01",
            "name": "AskUserQuestion",
            "params": {
                "questions": [
                    {
                        "question": "Which API?",
                        "header": "API",
                        "options": [{"label": "REST", "description": "HTTP"}, {"label": "gRPC"}],
                        "multiSelect": false
                    },
                    {
                        "question": "Which transports?",
                        "header": "Transports",
                        "options": [{"label": "http"}, {"label": "ws"}],
                        "multiSelect": true
                    }
                ]
            }
        });
        let mapped = map_inbound(QuestionProvider::ClaudeCode, &frame, "claude-s").expect("mapped");
        let questions = questionnaire(&mapped.request);
        assert!(questions[1].is_multi_select);
        assert!(
            questions
                .iter()
                .all(|question| question.is_secret.is_none())
        );
        let outbound = map_outbound(
            QuestionProvider::ClaudeCode,
            mapped.native_id.as_ref(),
            questions,
            &[
                q_answer(questions[0].id.as_str(), &["REST"], None),
                q_answer(questions[1].id.as_str(), &["http", "ws"], None),
            ],
            QuestionAnswerDisposition::Answered,
        );
        // Keyed by question text; multi-select is one comma-joined string.
        assert_eq!(outbound["result"]["answers"]["Which API?"], "REST");
        assert_eq!(
            outbound["result"]["answers"]["Which transports?"],
            "http, ws"
        );
        assert!(outbound["result"].get("answers").is_some());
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
        let questions = questionnaire(&mapped.request);
        assert!(questions[0].is_multi_select);
        let details = questions[0].option_details.as_ref().expect("option ids");
        assert_eq!(details[0].id, "opt-sqlite");
        assert_eq!(details[0].description.as_deref(), Some("local"));
        let outbound = map_outbound(
            QuestionProvider::CursorAcp,
            Some(&json!(21)),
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
            Some(&json!(21)),
            questions,
            &[],
            QuestionAnswerDisposition::Skipped,
        );
        assert_eq!(skipped["result"]["outcome"]["outcome"], "skipped");
        let cancelled = map_outbound(
            QuestionProvider::CursorAcp,
            Some(&json!(21)),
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
        let questions = questionnaire(&mapped.request);
        assert_eq!(questions[0].input_kind(), QuestionInputKind::Secret);

        let outbound = map_outbound(
            QuestionProvider::Codex,
            mapped.native_id.as_ref(),
            questions,
            &[q_answer("api_key", &[], Some("dummy-test-token"))],
            QuestionAnswerDisposition::Answered,
        );
        assert_eq!(
            outbound["result"]["answers"]["api_key"]["answers"][0],
            "dummy-test-token"
        );

        let redacted = redact_questionnaire_answers(
            &mapped.request.kind,
            &[q_answer("api_key", &[], Some("dummy-test-token"))],
        );
        assert_eq!(redacted[0].selected, Vec::<String>::new());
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
            None,
            &[],
            &[],
            QuestionAnswerDisposition::Answered,
        );
        assert!(reply.get("error").is_some());
        // ACP is a different transport and IS supported.
        assert!(map_inbound(QuestionProvider::CursorAcp, &json!({
            "id": 1, "method": "cursor/ask_question",
            "params": {"questions": [{"question": "Q", "options": [{"id": "a", "label": "A"}]}]}
        }), "c").is_some());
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
            "id": "toolu_1",
            "name": "AskUserQuestion",
            "params": {"questions": [{"id": "q", "question": "Which?", "options": ["A"]}]}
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
