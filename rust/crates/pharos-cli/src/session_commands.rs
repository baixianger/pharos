//! Machine observations and Session operations over the ordinary owner API.
//! No discovery registry, implicit attach, redirect, retry or local fallback.
use serde_json::{Value, json};
use std::{collections::HashMap, fs, process::ExitCode, time::Duration};

pub(crate) const HELP: &str = "pharos machine list|get|sessions|usage [--machine ID]; pharos session list --machine ID; pharos session get|history|config|send|stop|revive --session ID. Remote Session IDs use peer:OWNER:SESSION. send requires --text TEXT or --text-file PATH and --request-id ID. Use --owner-token-file PATH, optional --base-url URL / --data-dir PATH. JSON observations retain stale/provenance/capability fields. Unsupported operations fail explicitly. Transport failures have unknown outcomes: inspect owner history before any retry.";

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
    required(options, "--owner-token-file")?;
    Ok(Request {
        method,
        path,
        body: json!({}),
    })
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
    let mut url = crate::chat_commands::base_url(
        options.get("--data-dir").map(String::as_str),
        options.get("--base-url").map(String::as_str),
    )
    .map_err(|e| (2, e))?;
    url.path_segments_mut()
        .map_err(|_| (2, "invalid base URL".into()))?
        .pop_if_empty()
        .extend(["api", "v1"])
        .extend(&request.path);
    let token =
        crate::chat_commands::token_file(&options["--owner-token-file"]).map_err(|e| (1, e))?;
    let timeout = if request.method == "GET" { 30 } else { 310 };
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(timeout))
        .build();
    let http = agent
        .request(request.method, url.as_str())
        .set("authorization", &format!("Bearer {token}"));
    let response = if request.method == "GET" {
        http.call()
    } else {
        http.send_json(request.body)
    };
    match response {
        Ok(response) => response.into_json().map_err(|_| (1,"invalid API response; inspect owner state before retrying an action".into())),
        Err(ureq::Error::Status(code, response)) => {
            let value = response.into_json::<Value>().unwrap_or(Value::Null);
            let code_name = value["error"]["code"].as_str().unwrap_or("requestRejected");
            Err((1, format!("HTTP {code}: {code_name}")))
        }
        Err(_) => Err((1,"HTTP transport failed; action outcome is unknown. Inspect owner history before any retry.".into())),
    }
}
