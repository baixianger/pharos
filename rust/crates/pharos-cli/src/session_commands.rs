//! Machine observations and Session operations over the ordinary owner API.
//! No discovery registry, implicit attach, redirect, retry or local fallback.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    process::ExitCode,
};

pub(crate) const HELP: &str = "pharos machine list|get|sessions|usage [--machine ID]; pharos machine discover [--wait-ms 2000]; pharos session list --machine ID; pharos session get|history|config|send|status|stop|revive --session ID. Remote Session IDs use peer:OWNER:SESSION. send requires --text TEXT or --text-file PATH and --request-id ID. status reports display-only agent state (ADR-0016): explicit --session/--state, or stdin hook JSON (session_id + hook_event_name) via --from-hook-stdin / non-TTY stdin; optional --vendor NAME. Use --owner-token-file PATH (alias --node-token-file), optional --base-url URL / --data-dir PATH. JSON observations retain stale/provenance/capability fields. Unsupported operations fail explicitly. Transport failures have unknown outcomes: inspect node history before any retry.";

const STATUS_STATES: &[&str] = &["idle", "working", "waiting_human", "offline", "unknown"];
const STATUS_STDIN_MAX: usize = 64 * 1024;

struct Request {
    method: &'static str,
    path: Vec<String>,
    body: Value,
}

#[derive(Debug, PartialEq, Eq)]
struct StatusObservation {
    vendor_session_id: String,
    state: &'static str,
    hook_event_name: Option<String>,
    vendor: Option<String>,
    skipped: Option<&'static str>,
}

fn required<'a>(options: &'a HashMap<String, String>, key: &str) -> Result<&'a str, String> {
    options
        .get(key)
        .map(String::as_str)
        .ok_or_else(|| format!("{key} is required"))
}

fn prepare(
    machine: bool,
    operation: &str,
    options: &HashMap<String, String>,
) -> Result<Request, String> {
    let (method, path, permitted) = if machine {
        match operation {
            "list" => ("GET", vec!["hosts".into()], vec![]),
            "discover" => (
                "POST",
                vec!["machines".into(), "discovery".into()],
                vec!["--wait-ms"],
            ),
            "get" => (
                "GET",
                vec!["hosts".into(), required(options, "--machine")?.into()],
                vec!["--machine"],
            ),
            "sessions" | "usage" => (
                "GET",
                vec![
                    "machines".into(),
                    required(options, "--machine")?.into(),
                    operation.into(),
                ],
                vec!["--machine"],
            ),
            _ => return Err("unknown machine command".into()),
        }
    } else if operation == "list" {
        (
            "GET",
            vec![
                "machines".into(),
                required(options, "--machine")?.into(),
                "sessions".into(),
            ],
            vec!["--machine"],
        )
    } else {
        let id = required(options, "--session")?;
        // A malformed namespaced identity must never degrade into a local ID.
        if let Some(rest) = id.strip_prefix("peer:") {
            let (owner, session) = rest
                .split_once(':')
                .ok_or("remote Session ID requires peer:OWNER:SESSION")?;
            if owner.is_empty() || session.is_empty() {
                return Err("remote Session ID requires peer:OWNER:SESSION".into());
            }
        }
        let mut path = vec!["sessions".into(), id.into()];
        let (method, permitted) = match operation {
            "get" => ("GET", vec!["--session"]),
            "history" | "config" => {
                path.push(operation.into());
                ("GET", vec!["--session"])
            }
            "stop" | "revive" => {
                path.push(operation.into());
                ("POST", vec!["--session"])
            }
            "send" => {
                required(options, "--request-id")?;
                if options.contains_key("--text") == options.contains_key("--text-file") {
                    return Err("send requires exactly one of --text or --text-file".into());
                }
                path.push("messages".into());
                (
                    "POST",
                    vec!["--session", "--text", "--text-file", "--request-id"],
                )
            }
            _ => return Err("unknown session command".into()),
        };
        (method, path, permitted)
    };
    for key in options.keys() {
        if ![
            "--base-url",
            "--data-dir",
            "--owner-token-file",
            "--node-token-file",
        ]
        .contains(&key.as_str())
            && !permitted.contains(&key.as_str())
        {
            return Err(format!("{key} is not valid for this command"));
        }
    }
    let body = if machine && operation == "discover" {
        let wait = options
            .get("--wait-ms")
            .map(|s| s.parse::<u64>())
            .transpose()
            .map_err(|_| "invalid --wait-ms")?
            .unwrap_or(2000);
        if !(250..=10_000).contains(&wait) {
            return Err("--wait-ms must be between250 and10000".into());
        }
        json!({"waitMs":wait})
    } else {
        json!({})
    };
    required(options, "--owner-token-file")?;
    Ok(Request { method, path, body })
}

/// Map verified Claude/Codex/Cursor hook_event_name (+ optional fields) to ADR-0016 states.
/// Returns None to skip (e.g. subagent events must not rewrite the parent session).
pub(crate) fn map_hook_event_to_state(
    event: &str,
    tool_name: Option<&str>,
    notification_type: Option<&str>,
) -> Option<&'static str> {
    match event {
        // Claude / Codex / Gemini-style PascalCase
        "SessionStart" => Some("idle"),
        "UserPromptSubmit" | "PreInvocation" | "PostInvocation" | "PostToolUse"
        | "PostToolUseFailure" | "PostToolBatch" | "PreModelRequest" | "PostModelRequest" => {
            Some("working")
        }
        "PreToolUse" => {
            if tool_name == Some("AskUserQuestion") || tool_name == Some("ask_question") {
                Some("waiting_human")
            } else {
                Some("working")
            }
        }
        "PermissionRequest" => Some("waiting_human"),
        "Notification" => match notification_type {
            Some("permission_prompt")
            | Some("agent_needs_input")
            | Some("elicitation_dialog")
            | Some("elicitation_url_dialog") => Some("waiting_human"),
            Some("idle_prompt") | Some("agent_completed") => Some("idle"),
            _ => Some("unknown"),
        },
        "Stop" => Some("idle"),
        "StopFailure" | "Interrupt" => Some("unknown"),
        "SessionEnd" => Some("offline"),
        "SubagentStart" | "SubagentStop" => None,
        // Cursor camelCase (ADR-0016 vendor mapping)
        "sessionStart" => Some("idle"),
        "beforeSubmitPrompt" | "preToolUse" | "postToolUse" | "postToolUseFailure" => {
            Some("working")
        }
        "stop" | "afterAgentResponse" => Some("idle"),
        "sessionEnd" => Some("offline"),
        "subagentStart" | "subagentStop" => None,
        _ => Some("unknown"),
    }
}

/// Antigravity/agy stdin omits `hook_event_name`; infer from documented payload shape.
fn infer_agy_hook_event(hook: &Value) -> Option<String> {
    if hook.get("terminationReason").is_some() || hook.get("fullyIdle").is_some() {
        return Some("Stop".into());
    }
    if hook.get("toolCall").is_some() {
        // PostToolUse carries optional `error`; PreToolUse does not. Prefer Post when present,
        // else Pre — both map to working (ask_question → waiting_human via tool name).
        return Some(if hook.get("error").is_some() {
            "PostToolUse".into()
        } else {
            "PreToolUse".into()
        });
    }
    if hook.get("invocationNum").is_some() {
        return Some("PreInvocation".into());
    }
    // SessionStart: common fields only (conversationId + workspace metadata).
    if hook.get("conversationId").is_some() || hook.get("workspacePaths").is_some() {
        return Some("SessionStart".into());
    }
    None
}

fn stdin_is_tty() -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::isatty(libc::STDIN_FILENO) == 1 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn read_hook_stdin() -> Result<Value, String> {
    let mut buf = Vec::new();
    io::stdin()
        .take(STATUS_STDIN_MAX as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| "cannot read hook stdin".to_string())?;
    if buf.len() > STATUS_STDIN_MAX {
        return Err("hook stdin exceeds 64KiB".into());
    }
    if buf.iter().all(u8::is_ascii_whitespace) {
        return Err("hook stdin is empty".into());
    }
    serde_json::from_slice(&buf).map_err(|_| "hook stdin must be JSON".into())
}

fn parse_status_observation(
    options: &HashMap<String, String>,
    from_hook_stdin: bool,
    hook: Option<Value>,
) -> Result<StatusObservation, String> {
    let vendor = options.get("--vendor").cloned();
    if let Some(state) = options.get("--state") {
        if !STATUS_STATES.contains(&state.as_str()) {
            return Err(
                "status requires --state idle|working|waiting_human|offline|unknown".into(),
            );
        }
    }
    let explicit_session = options.get("--session").cloned();
    let explicit_state = options
        .get("--state")
        .map(|s| {
            // SAFETY: validated above when present.
            STATUS_STATES
                .iter()
                .copied()
                .find(|v| *v == s.as_str())
                .ok_or_else(|| {
                    "status requires --state idle|working|waiting_human|offline|unknown".to_string()
                })
        })
        .transpose()?;

    if let Some(hook) = hook {
        // Claude/Codex: session_id. Cursor: conversation_id. Antigravity/agy: conversationId.
        let session_id = hook
            .get("session_id")
            .or_else(|| hook.get("conversation_id"))
            .or_else(|| hook.get("conversationId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "hook stdin requires session_id, conversation_id, or conversationId".to_string()
            })?;
        let inferred = infer_agy_hook_event(&hook);
        let event = hook
            .get("hook_event_name")
            .or_else(|| hook.get("hookEventName"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or(inferred)
            .ok_or_else(|| {
                "hook stdin requires hook_event_name / hookEventName (or agy-shaped fields)"
                    .to_string()
            })?;
        let tool_name = hook
            .get("tool_name")
            .and_then(Value::as_str)
            .or_else(|| {
                hook.get("toolCall")
                    .and_then(|v| v.get("name"))
                    .and_then(Value::as_str)
            });
        let notification_type = hook.get("notification_type").and_then(Value::as_str);
        let mapped = map_hook_event_to_state(&event, tool_name, notification_type);
        if mapped.is_none() {
            return Ok(StatusObservation {
                vendor_session_id: session_id.to_owned(),
                state: "unknown",
                hook_event_name: Some(event),
                vendor,
                skipped: Some("subagent"),
            });
        }
        let state = explicit_state.unwrap_or_else(|| mapped.unwrap());
        let vendor_session_id = explicit_session.unwrap_or_else(|| session_id.to_owned());
        return Ok(StatusObservation {
            vendor_session_id,
            state,
            hook_event_name: Some(event),
            vendor,
            skipped: None,
        });
    }

    if from_hook_stdin {
        return Err("hook stdin is required with --from-hook-stdin".into());
    }
    let vendor_session_id =
        explicit_session.ok_or_else(|| "--session is required without hook stdin".to_string())?;
    if let Some(rest) = vendor_session_id.strip_prefix("peer:") {
        let (owner, session) = rest
            .split_once(':')
            .ok_or("remote Session ID requires peer:OWNER:SESSION")?;
        if owner.is_empty() || session.is_empty() {
            return Err("remote Session ID requires peer:OWNER:SESSION".into());
        }
    }
    let state = explicit_state.ok_or_else(|| {
        "--state is required without hook stdin (or pass --from-hook-stdin)".to_string()
    })?;
    Ok(StatusObservation {
        vendor_session_id,
        state,
        hook_event_name: None,
        vendor,
        skipped: None,
    })
}

fn status_body(obs: &StatusObservation) -> Value {
    let mut body = json!({
        "vendorSessionId": obs.vendor_session_id,
        "state": obs.state,
    });
    if let Some(event) = &obs.hook_event_name {
        body["hookEventName"] = json!(event);
    }
    if let Some(vendor) = &obs.vendor {
        body["vendor"] = json!(vendor);
    }
    body
}

fn parse_args(
    args: &[String],
) -> Result<(HashMap<String, String>, bool), (u8, String)> {
    let mut options = HashMap::new();
    let mut from_hook_stdin = false;
    let mut i = 0;
    while i < args.len() {
        let key = &args[i];
        if key == "--from-hook-stdin" {
            if from_hook_stdin {
                return Err((2, "duplicate --from-hook-stdin".into()));
            }
            from_hook_stdin = true;
            i += 1;
            continue;
        }
        if !key.starts_with("--") {
            return Err((2, "options require non-empty values".into()));
        }
        let value = args
            .get(i + 1)
            .ok_or((2, "option requires a value".to_string()))?;
        if value.starts_with("--")
            || value.trim().is_empty()
            || (key != "--text" && value.chars().any(char::is_control))
        {
            return Err((2, "options require non-empty values".into()));
        }
        if options.insert(key.clone(), value.clone()).is_some() {
            return Err((2, format!("duplicate {key}")));
        }
        i += 2;
    }
    Ok((options, from_hook_stdin))
}

/// `--node-token-file` is a terminology alias for `--owner-token-file` (wire/config key kept).
fn normalize_node_token_alias(options: &mut HashMap<String, String>) -> Result<(), (u8, String)> {
    if let Some(v) = options.remove("--node-token-file") {
        if options.contains_key("--owner-token-file") {
            return Err((2, "--node-token-file and --owner-token-file conflict".into()));
        }
        options.insert("--owner-token-file".into(), v);
    }
    Ok(())
}

pub(crate) fn run(machine: bool, args: Vec<String>) -> ExitCode {
    match execute(machine, args) {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err((code, message)) => {
            eprintln!("error: {message}");
            ExitCode::from(code)
        }
    }
}

fn execute(machine: bool, args: Vec<String>) -> Result<Value, (u8, String)> {
    let operation = args.first().ok_or_else(|| (2, HELP.into()))?;
    if matches!(operation.as_str(), "help" | "--help" | "-h") {
        return Ok(json!({"usage":HELP}));
    }
    let (mut options, from_hook_stdin) = parse_args(&args[1..])?;
    normalize_node_token_alias(&mut options)?;

    if !machine && operation == "status" {
        for key in options.keys() {
            if ![
                "--base-url",
                "--data-dir",
                "--owner-token-file",
                "--session",
                "--state",
                "--vendor",
            ]
            .contains(&key.as_str())
            {
                return Err((2, format!("{key} is not valid for this command")));
            }
        }
        required(&options, "--owner-token-file").map_err(|e| (2, e))?;
        let want_stdin = from_hook_stdin
            || options.get("--session").is_none()
            || options.get("--state").is_none();
        let hook = if want_stdin {
            if !from_hook_stdin && stdin_is_tty() {
                return Err((
                    2,
                    "status needs --session and --state, or non-TTY hook stdin / --from-hook-stdin"
                        .into(),
                ));
            }
            Some(read_hook_stdin().map_err(|e| (2, e))?)
        } else {
            None
        };
        let obs = parse_status_observation(&options, from_hook_stdin, hook).map_err(|e| (2, e))?;
        if let Some(reason) = obs.skipped {
            return Ok(json!({"skipped": true, "reason": reason}));
        }
        return crate::owner_api::request(
            "POST",
            &["sessions".into(), "status".into()],
            status_body(&obs),
            &options,
        );
    }

    // Validate destination and all flags before reading files or environment.
    let mut request = prepare(machine, operation, &options).map_err(|e| (2, e))?;
    if !machine && operation == "send" {
        let text = match options.get("--text") {
            Some(text) => text.clone(),
            None => fs::read_to_string(&options["--text-file"])
                .map_err(|_| (1, "cannot read text file".into()))?,
        };
        if text.trim().is_empty() {
            return Err((2, "text must not be blank".into()));
        }
        request.body = json!({"text":text,"requestId":options["--request-id"]});
    }
    crate::owner_api::request(request.method, &request.path, request.body, &options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_verified_claude_and_codex_events() {
        assert_eq!(map_hook_event_to_state("SessionStart", None, None), Some("idle"));
        assert_eq!(
            map_hook_event_to_state("UserPromptSubmit", None, None),
            Some("working")
        );
        assert_eq!(
            map_hook_event_to_state("PreToolUse", Some("Bash"), None),
            Some("working")
        );
        assert_eq!(
            map_hook_event_to_state("PreToolUse", Some("AskUserQuestion"), None),
            Some("waiting_human")
        );
        assert_eq!(
            map_hook_event_to_state("PermissionRequest", Some("Bash"), None),
            Some("waiting_human")
        );
        assert_eq!(
            map_hook_event_to_state("Notification", None, Some("permission_prompt")),
            Some("waiting_human")
        );
        assert_eq!(
            map_hook_event_to_state("Notification", None, Some("idle_prompt")),
            Some("idle")
        );
        assert_eq!(map_hook_event_to_state("Stop", None, None), Some("idle"));
        assert_eq!(
            map_hook_event_to_state("StopFailure", None, None),
            Some("unknown")
        );
        assert_eq!(
            map_hook_event_to_state("Interrupt", None, None),
            Some("unknown")
        );
        assert_eq!(
            map_hook_event_to_state("SessionEnd", None, None),
            Some("offline")
        );
        assert_eq!(map_hook_event_to_state("SubagentStart", None, None), None);
        assert_eq!(map_hook_event_to_state("SubagentStop", None, None), None);
        assert_eq!(map_hook_event_to_state("sessionStart", None, None), Some("idle"));
        assert_eq!(
            map_hook_event_to_state("beforeSubmitPrompt", None, None),
            Some("working")
        );
        assert_eq!(map_hook_event_to_state("stop", None, None), Some("idle"));
        assert_eq!(
            map_hook_event_to_state("sessionEnd", None, None),
            Some("offline")
        );
        assert_eq!(map_hook_event_to_state("subagentStart", None, None), None);
    }

    #[test]
    fn parses_cursor_conversation_id_as_vendor_session() {
        let options = HashMap::new();
        let hook = json!({
            "conversation_id": "conv_cursor_1",
            "hook_event_name": "beforeSubmitPrompt"
        });
        let obs = parse_status_observation(&options, true, Some(hook)).unwrap();
        assert_eq!(obs.vendor_session_id, "conv_cursor_1");
        assert_eq!(obs.state, "working");
    }

    #[test]
    fn parses_agy_conversation_id_without_hook_event_name() {
        let mut options = HashMap::new();
        options.insert("--vendor".into(), "agy".into());
        let start = json!({
            "conversationId": "ec33ebf9-0cba-4100-8142-c61503f6c587",
            "workspacePaths": ["/workspace/project"],
            "modelName": "gemini-3.6-flash-medium"
        });
        let obs = parse_status_observation(&options, true, Some(start)).unwrap();
        assert_eq!(obs.vendor_session_id, "ec33ebf9-0cba-4100-8142-c61503f6c587");
        assert_eq!(obs.state, "idle");
        assert_eq!(obs.hook_event_name.as_deref(), Some("SessionStart"));
        assert_eq!(obs.vendor.as_deref(), Some("agy"));

        let working = json!({
            "conversationId": "ec33ebf9-0cba-4100-8142-c61503f6c587",
            "invocationNum": 1,
            "initialNumSteps": 2
        });
        assert_eq!(
            parse_status_observation(&options, true, Some(working))
                .unwrap()
                .state,
            "working"
        );

        let ask = json!({
            "conversationId": "ec33ebf9-0cba-4100-8142-c61503f6c587",
            "toolCall": { "name": "ask_question", "args": {} },
            "stepIdx": 0
        });
        assert_eq!(
            parse_status_observation(&options, true, Some(ask))
                .unwrap()
                .state,
            "waiting_human"
        );

        let stop = json!({
            "conversationId": "ec33ebf9-0cba-4100-8142-c61503f6c587",
            "executionNum": 1,
            "terminationReason": "model_stop",
            "fullyIdle": true
        });
        assert_eq!(
            parse_status_observation(&options, true, Some(stop))
                .unwrap()
                .state,
            "idle"
        );

        let camel = json!({
            "conversationId": "agy-camel",
            "hookEventName": "PreInvocation",
            "invocationNum": 0,
            "initialNumSteps": 1
        });
        let obs = parse_status_observation(&options, true, Some(camel)).unwrap();
        assert_eq!(obs.state, "working");
        assert_eq!(obs.hook_event_name.as_deref(), Some("PreInvocation"));
    }

    #[test]
    fn parses_hook_stdin_observation_without_hardcoded_session() {
        let options = HashMap::new();
        let hook = json!({
            "session_id": "thr_abc",
            "hook_event_name": "UserPromptSubmit"
        });
        let obs = parse_status_observation(&options, true, Some(hook)).unwrap();
        assert_eq!(
            obs,
            StatusObservation {
                vendor_session_id: "thr_abc".into(),
                state: "working",
                hook_event_name: Some("UserPromptSubmit".into()),
                vendor: None,
                skipped: None,
            }
        );
        assert_eq!(
            status_body(&obs),
            json!({"vendorSessionId":"thr_abc","state":"working","hookEventName":"UserPromptSubmit"})
        );
    }

    #[test]
    fn explicit_state_overrides_mapped_hook_event() {
        let mut options = HashMap::new();
        options.insert("--state".into(), "offline".into());
        options.insert("--vendor".into(), "codex".into());
        let hook = json!({"session_id":"s1","hook_event_name":"Stop"});
        let obs = parse_status_observation(&options, true, Some(hook)).unwrap();
        assert_eq!(obs.state, "offline");
        assert_eq!(obs.vendor.as_deref(), Some("codex"));
    }

    #[test]
    fn skips_subagent_events() {
        let options = HashMap::new();
        let hook = json!({"session_id":"parent","hook_event_name":"SubagentStart"});
        let obs = parse_status_observation(&options, true, Some(hook)).unwrap();
        assert_eq!(obs.skipped, Some("subagent"));
    }
}
