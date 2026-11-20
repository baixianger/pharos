//! Machine observations and Session operations over the ordinary owner API.
//! No discovery registry, implicit attach, redirect, retry or local fallback.
use serde_json::{Value, json};
use std::{collections::HashMap, fs, process::ExitCode};

pub(crate) const HELP: &str = "pharos machine list|get|sessions|usage [--machine ID]; pharos machine discover [--wait-ms 2000]; pharos session list --machine ID; pharos session get|history|config|send|stop|revive --session ID. Remote Session IDs use peer:OWNER:SESSION. send requires --text TEXT or --text-file PATH and --request-id ID. Use --owner-token-file PATH, optional --base-url URL / --data-dir PATH. JSON observations retain stale/provenance/capability fields. Unsupported operations fail explicitly. Transport failures have unknown outcomes: inspect owner history before any retry.";

struct Request {
    method: &'static str,
    path: Vec<String>,
    body: Value,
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
        if !["--base-url", "--data-dir", "--owner-token-file"].contains(&key.as_str())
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
    let mut options = HashMap::new();
    let (pairs, remainder) = args[1..].as_chunks::<2>();
    for pair in pairs {
        if !pair[0].starts_with("--")
            || pair[1].starts_with("--")
            || pair[1].trim().is_empty()
            || (pair[0] != "--text" && pair[1].chars().any(char::is_control))
        {
            return Err((2, "options require non-empty values".into()));
        }
        if options.insert(pair[0].clone(), pair[1].clone()).is_some() {
            return Err((2, format!("duplicate {}", pair[0])));
        }
    }
    if !remainder.is_empty() {
        return Err((2, "option requires a value".into()));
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
