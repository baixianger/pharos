//! Signed machine pairing through the running owner API. Secret-bearing input
//! and results use private files; stdout never contains an invitation/nonce.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
    process::ExitCode,
};
pub(crate) const HELP: &str = "pharos pairing status|activate; pharos pairing route --machine ID [--transport iroh | --transport tcp --host HOST --port PORT]; pharos pairing invite --out PRIVATE_FILE [--roles host,replica] [--lifetime-ms 600000]; pharos pairing join --invitation-file PRIVATE_FILE --out PRIVATE_FILE; pharos pairing publish --invitation-file PRIVATE_FILE --acceptance-file PRIVATE_JOIN_RESULT --out PRIVATE_FILE. All require --owner-token-file PATH, optional --base-url URL / --data-dir PATH. Files are absolute, private and never overwritten. Activation is not reachability. Never automatically replay an unknown outcome.";
fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW).mode(0o600);
    }
    options
}
fn private_json(path: &str) -> Result<Value, (u8, String)> {
    let file = options()
        .read(true)
        .open(path)
        .map_err(|_| (1, "cannot open private pairing file".into()))?;
    let meta = file
        .metadata()
        .map_err(|_| (1, "cannot inspect pairing file".into()))?;
    if !meta.is_file() {
        return Err((1, "pairing input must be a private regular file".into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
            return Err((
                1,
                "pairing input must belong to this user with mode0600".into(),
            ));
        }
    }
    let mut body = Vec::new();
    file.take(1_048_577)
        .read_to_end(&mut body)
        .map_err(|_| (1, "cannot read pairing input".into()))?;
    if body.len() > 1_048_576 {
        return Err((1, "pairing input exceeds limit".into()));
    }
    serde_json::from_slice(&body).map_err(|_| (1, "invalid pairing JSON file".into()))
}
fn required<'a>(options: &'a HashMap<String, String>, key: &str) -> Result<&'a str, (u8, String)> {
    options
        .get(key)
        .map(String::as_str)
        .ok_or_else(|| (2, format!("{key} is required")))
}
fn execute(args: Vec<String>) -> Result<Value, (u8, String)> {
    let operation = args.first().ok_or_else(|| (2, HELP.into()))?;
    if matches!(operation.as_str(), "help" | "--help" | "-h") {
        return Ok(json!({"usage":HELP}));
    }
    let mut flags = HashMap::new();
    let (pairs, remainder) = args[1..].as_chunks::<2>();
    if !remainder.is_empty() {
        return Err((2, "option requires a value".into()));
    }
    for pair in pairs {
        if !pair[0].starts_with("--")
            || pair[1].starts_with("--")
            || pair[1].trim().is_empty()
            || pair[1].chars().any(char::is_control)
        {
            return Err((2, "options require nonempty values".into()));
        }
        if flags.insert(pair[0].clone(), pair[1].clone()).is_some() {
            return Err((2, format!("duplicate {}", pair[0])));
        }
    }
    let permitted: &[&str] = match operation.as_str() {
        "status" | "activate" => &[],
        "route" => &["--machine", "--transport", "--host", "--port"],
        "invite" => &["--out", "--roles", "--lifetime-ms"],
        "join" => &["--invitation-file", "--out"],
        "publish" => &["--invitation-file", "--acceptance-file", "--out"],
        _ => return Err((2, "unknown pairing command".into())),
    };
    for key in flags.keys() {
        if !["--owner-token-file", "--base-url", "--data-dir"].contains(&key.as_str())
            && !permitted.contains(&key.as_str())
        {
            return Err((2, format!("{key} is not valid for this pairing command")));
        }
    }
    required(&flags, "--owner-token-file")?;
    if ["invite", "join", "publish"].contains(&operation.as_str()) {
        required(&flags, "--out")?;
    }
    if ["join", "publish"].contains(&operation.as_str()) {
        required(&flags, "--invitation-file")?;
    }
    if operation == "publish" {
        required(&flags, "--acceptance-file")?;
    }
    for key in [
        "--out",
        "--invitation-file",
        "--acceptance-file",
        "--owner-token-file",
    ] {
        if let Some(path) = flags.get(key)
            && !Path::new(path).is_absolute()
        {
            return Err((2, format!("{key} requires an absolute path")));
        }
    }
    let body = match operation.as_str() {
        "route" => {
            let machine = required(&flags, "--machine")?;
            let route = match flags.get("--transport").map(String::as_str) {
                Some("tcp") => {
                    let host = required(&flags, "--host")?;
                    let port = required(&flags, "--port")?
                        .parse::<u16>()
                        .ok()
                        .filter(|v| *v > 0)
                        .ok_or_else(|| (2, "TCP port must be between1 and65535".into()))?;
                    if host.len() > 253
                        || host
                            .chars()
                            .any(|c| c.is_whitespace() || c.is_control() || "/@?#".contains(c))
                    {
                        return Err((2, "invalid TCP address hint".into()));
                    }
                    json!({"transport":"tcp","host":host,"port":port})
                }
                Some("iroh") | None => {
                    if flags.contains_key("--host") || flags.contains_key("--port") {
                        return Err((2, "TCP address requires --transport tcp".into()));
                    }
                    json!({"transport":"iroh"})
                }
                _ => {
                    return Err((
                        2,
                        "transport must be tcp or iroh; no automatic fallback".into(),
                    ));
                }
            };
            json!({"machineId":machine,"route":route})
        }
        "invite" => {
            let roles: Vec<_> = flags
                .get("--roles")
                .map(String::as_str)
                .unwrap_or("host,replica")
                .split(',')
                .collect();
            if roles.iter().any(|r| r.is_empty() || r.trim() != *r) {
                return Err((2, "invalid roles".into()));
            }
            let lifetime = flags
                .get("--lifetime-ms")
                .map(|s| s.parse::<i64>())
                .transpose()
                .map_err(|_| (2, "invalid lifetime".into()))?
                .unwrap_or(600_000);
            if !(1_000..=86_400_000).contains(&lifetime) {
                return Err((2, "lifetime must be between one second and one day".into()));
            }
            json!({"roles":roles,"lifetimeMs":lifetime})
        }
        "join" => json!({"invitation":private_json(&flags["--invitation-file"])?}),
        "publish" => {
            let invitation = private_json(&flags["--invitation-file"])?;
            let accepted = private_json(&flags["--acceptance-file"])?;
            if !accepted["admission"]["acceptance"].is_object() || !accepted["contact"].is_object()
            {
                return Err((
                    2,
                    "acceptance file must contain a private pairing join result".into(),
                ));
            }
            json!({"invitation":invitation,"acceptance":accepted["admission"]["acceptance"],"contact":accepted["contact"]})
        }
        _ => json!({}),
    };
    // Reserve the result before any request can mutate owner state. On failure
    // the empty private reservation is retained, never deleted or overwritten.
    let mut output: Option<File> = flags
        .get("--out")
        .map(|path| {
            options()
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(|_| {
                    (
                        1,
                        "cannot reserve new private output; existing files are never overwritten"
                            .into(),
                    )
                })
        })
        .transpose()?;
    let route_read = operation == "route" && !flags.contains_key("--transport");
    let method = if operation == "status" || route_read {
        "GET"
    } else {
        "POST"
    };
    let endpoint = if operation == "invite" {
        "invitations"
    } else {
        operation
    };
    let mut path = vec!["pairing".into(), endpoint.into()];
    if route_read {
        path.push(flags["--machine"].clone());
    }
    let response = if operation == "activate" {
        crate::owner_api::request_without_body(method, &path, &flags)?
    } else {
        crate::owner_api::request(method, &path, body, &flags)?
    };
    if let Some(file) = output.as_mut() {
        let data = serde_json::to_vec_pretty(&response)
            .map_err(|_| (1, "cannot encode private result".into()))?;
        file.write_all(&data)
            .and_then(|_| file.write_all(b"\n"))
            .and_then(|_| file.sync_all())
            .map_err(|_| {
                (
                    1,
                    "result write failed; owner outcome may be committed; inspect before retrying"
                        .into(),
                )
            })?;
        let path = &flags["--out"];
        if let Some(parent) = Path::new(path).parent() {
            File::open(parent).and_then(|f| f.sync_all()).map_err(|_| {
                (
                    1,
                    "cannot sync result directory; inspect owner state before retrying".into(),
                )
            })?;
        }
        return Ok(if operation == "invite" {
            json!({"invitationFile":path})
        } else {
            json!({"resultFile":path,"runtime":response["runtime"],"activationError":response["activationError"],"replayed":response["admission"]["replayed"]})
        });
    }
    Ok(response)
}
pub(crate) fn run(args: Vec<String>) -> ExitCode {
    match execute(args) {
        Ok(value) => {
            let partial = !value["activationError"].is_null();
            println!("{value}");
            if partial {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err((code, message)) => {
            eprintln!("error: {message}");
            ExitCode::from(code)
        }
    }
}
