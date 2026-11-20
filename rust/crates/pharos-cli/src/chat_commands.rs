//! HTTP-only chat commands. Parse the entire destination before any file/env I/O.
use pharos_protocol::chat::ConversationRef;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};
use url::Url;
#[path = "thread_context_cli.rs"]
mod context;
#[path = "thread_summary_cli.rs"]
mod summary;
const HELP: &str = "channel create|list|get|read|send|reply|join|leave --channel ID; thread create|list --channel ID; thread recent|read-all|summary|get|read|read-capability|send|reply|join|leave|assign|archive|reopen --channel ID --thread ID. Use --owner-token-file PATH or --token-file PATH; secrets never belong in arguments. Remote reads/replies: --origin-machine OWNER_ID --token-file PATH. Context: thread recent [--limit N --offset N --start MESSAGE_ID], thread read-all, thread summary [--summary-url URL --summary-model MODEL --summary-key-env ENV_NAME].";
struct Options {
    values: HashMap<String, Vec<String>>,
    clear_assignee: bool,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self, String> {
        let allowed = [
            "--channel",
            "--thread",
            "--title",
            "--project",
            "--member",
            "--idempotency-key",
            "--root-message",
            "--text",
            "--text-file",
            "--to",
            "--message",
            "--as",
            "--nick",
            "--session",
            "--assignee",
            "--since",
            "--start",
            "--offset",
            "--summary-url",
            "--summary-model",
            "--summary-key-env",
            "--summary-chunk-chars",
            "--summary-output-chars",
            "--summary-max-tokens",
            "--limit",
            "--base-url",
            "--data-dir",
            "--token-file",
            "--owner-token-file",
            "--origin-machine",
            "--token-out",
        ];
        let mut result = Self {
            values: HashMap::new(),
            clear_assignee: false,
        };
        let mut i = 0;
        while i < args.len() {
            let key = &args[i];
            if key == "--clear-assignee" {
                if result.clear_assignee {
                    return Err("duplicate --clear-assignee".into());
                }
                result.clear_assignee = true;
                i += 1;
                continue;
            }
            if !allowed.contains(&key.as_str()) {
                return Err(format!("unknown option {key}"));
            }
            let value = args
                .get(i + 1)
                .filter(|v| !v.starts_with("--") && !v.trim().is_empty())
                .ok_or_else(|| format!("{key} requires a value"))?;
            let values = result.values.entry(key.clone()).or_default();
            if !values.is_empty() && !matches!(key.as_str(), "--project" | "--member" | "--to") {
                return Err(format!("duplicate {key}"));
            }
            values.push(value.clone());
            i += 2;
        }
        Ok(result)
    }
    fn get(&self, key: &str) -> Option<&str> {
        self.values
            .get(key)
            .and_then(|v| v.first())
            .map(String::as_str)
    }
    fn required(&self, key: &str) -> Result<&str, String> {
        self.get(key).ok_or_else(|| format!("{key} is required"))
    }
    fn many(&self, key: &str) -> Vec<String> {
        self.values.get(key).cloned().unwrap_or_default()
    }
}
struct Request {
    method: &'static str,
    scope: Option<ConversationRef>,
    suffix: Vec<String>,
    body: Value,
    query: Vec<(String, String)>,
    save_capability: bool,
}
fn prepare(child: bool, operation: &str, options: &Options) -> Result<Request, String> {
    if let Some(owner) = options.get("--origin-machine") {
        if owner.is_empty() || owner.len() > 512 || owner.chars().any(char::is_control) {
            return Err("invalid --origin-machine".into());
        }
        if !matches!(
            operation,
            "get" | "read" | "recent" | "read-all" | "summary" | "reply"
        ) {
            return Err("paired Chat supports get/read/recent/read-all/summary/reply only".into());
        }
        if options.get("--token-file").is_none() || options.get("--owner-token-file").is_some() {
            return Err("--origin-machine requires a scoped --token-file".into());
        }
    }
    // The legacy migration guard deliberately precedes every other validation.
    if child && options.get("--channel").is_none() {
        return Err("Group conversations are now Channels. A child Thread command requires --channel PARENT; use `pharos channel ... --channel ID` for the old group.".into());
    }
    let parent_only = matches!(operation, "create" | "list");
    let scope = if child {
        let channel = options.required("--channel")?;
        if parent_only {
            if options.get("--thread").is_some() {
                return Err("child create/list uses only the parent --channel".into());
            }
            Some(ConversationRef::channel(channel))
        } else {
            Some(ConversationRef::thread(
                channel,
                options.required("--thread")?,
            ))
        }
    } else {
        if options.get("--thread").is_some() {
            return Err("a child Thread requires the `thread` command and both IDs".into());
        }
        if parent_only {
            if options.get("--channel").is_some() {
                return Err("Channel create/list does not take --channel".into());
            }
            None
        } else {
            Some(ConversationRef::channel(options.required("--channel")?))
        }
    };
    let mut request = Request {
        method: "GET",
        scope,
        suffix: vec![],
        body: Value::Null,
        query: vec![],
        save_capability: false,
    };
    match operation {
        "create" => {
            request.method = "POST";
            if child {
                request.suffix.push("threads".into());
            }
            request.body = json!({"title":options.required("--title")?,"projectIds":options.many("--project"),"idempotencyKey":options.required("--idempotency-key")?});
            if child {
                if let Some(root) = options.get("--root-message") {
                    request.body["rootMessageId"] = json!(root);
                }
            } else {
                request.body["memberIds"] = json!(options.many("--member"));
            }
        }
        "list" => {
            if child {
                request.suffix.push("threads".into());
            }
        }
        "get" => {}
        "read" => {
            if let Some(member) = options.get("--as") {
                request.suffix.extend(["members".into(), member.into()]);
            }
            request.suffix.push("messages".into());
            if let Some(since) = options.get("--since") {
                request.query.push(("since".into(), since.into()));
            }
            if let Some(limit) = options.get("--limit") {
                let n = limit
                    .parse::<u32>()
                    .map_err(|_| "--limit must be 1..=200")?;
                if !(1..=200).contains(&n) {
                    return Err("--limit must be 1..=200".into());
                }
                request.query.push(("limit".into(), limit.into()));
            }
        }
        "recent" | "read-all" | "summary" if child => {
            request.suffix.push("context".into());
            if options.get("--as").is_some() || options.get("--since").is_some() {
                return Err("context tools read the Thread history; use --start for an inclusive message anchor".into());
            }
            if operation == "recent" {
                for key in ["--limit", "--offset"] {
                    if let Some(value) = options.get(key) {
                        let n = value
                            .parse::<u64>()
                            .map_err(|_| format!("{key} must be a nonnegative integer"))?;
                        if (key == "--limit" && !(1..=200).contains(&n)) || n > i64::MAX as u64 {
                            return Err(format!("invalid {key}"));
                        }
                        request
                            .query
                            .push((key.trim_start_matches('-').into(), value.into()));
                    }
                }
                if let Some(start) = options.get("--start") {
                    request.query.push(("start".into(), start.into()));
                }
            } else {
                if ["--start", "--offset", "--limit"]
                    .iter()
                    .any(|key| options.get(key).is_some())
                {
                    return Err("read-all and summary consume the full captured Thread; use recent for a selected range".into());
                }
                request.query = vec![
                    ("oldest".into(), "true".into()),
                    ("limit".into(), "200".into()),
                ];
            }
        }
        "send" | "reply" => {
            request.method = "POST";
            request.suffix.push(
                if operation == "reply" {
                    "reply"
                } else {
                    "messages"
                }
                .into(),
            );
            if options.get("--text").is_some() == options.get("--text-file").is_some() {
                return Err("provide exactly one of --text or --text-file ABSOLUTE-PATH".into());
            }
            if let Some(path) = options.get("--text-file") {
                absolute(path, "--text-file")?;
            }
            request.body = json!({"targetMemberIds":options.many("--to")});
            if operation == "reply" {
                request.body["asMember"] = json!(options.required("--as")?);
                if options.get("--message").is_none() && options.get("--idempotency-key").is_none()
                {
                    return Err("reply requires --message or --idempotency-key".into());
                }
                if let Some(id) = options.get("--message") {
                    request.body["messageId"] = json!(id);
                }
            } else if let Some(id) = options.get("--message") {
                request.body["replyToMessageId"] = json!(id);
            }
            if let Some(key) = options.get("--idempotency-key") {
                request.body["idempotencyKey"] = json!(key);
            }
        }
        "read-capability" if child => {
            request.method = "POST";
            request.suffix.push("read-capabilities".into());
            request.body = json!({"memberId":options.required("--as")?});
            absolute(options.required("--token-out")?, "--token-out")?;
            request.save_capability = true;
        }
        "join" | "leave" | "ack" | "bind" => {
            let member = options.required("--as")?;
            request.method = if operation == "bind" { "PUT" } else { "POST" };
            request.suffix = if operation == "bind" {
                vec!["bindings".into(), member.into()]
            } else {
                vec!["members".into(), member.into(), operation.into()]
            };
            request.body = json!({});
            if operation == "join" {
                absolute(options.required("--token-out")?, "--token-out")?;
                request.save_capability = true;
                if let Some(nick) = options.get("--nick") {
                    request.body["nick"] = json!(nick);
                }
                if let Some(session) = options.get("--session") {
                    request.body["sessionId"] = json!(session);
                }
            } else if operation == "bind" {
                request.body["sessionId"] = json!(options.required("--session")?);
            } else if operation == "ack"
                && let Some(id) = options.get("--message")
            {
                request.body["upToMessageId"] = json!(id);
            }
        }
        "archive" | "reopen" if child => {
            request.method = "PATCH";
            request.body = json!({"status":if operation=="archive"{"archived"}else{"open"}});
        }
        "assign" if child => {
            request.method = "PATCH";
            if options.clear_assignee == options.get("--assignee").is_some() {
                return Err("choose --assignee MEMBER or --clear-assignee".into());
            }
            request.body = json!({"defaultAssigneeMemberId":options.get("--assignee")});
        }
        _ => return Err(format!("unknown chat operation {operation}; {HELP}")),
    }
    if ["--start", "--offset"]
        .iter()
        .any(|key| options.get(key).is_some())
        && !(child && operation == "recent")
    {
        return Err("--start and --offset require thread recent".into());
    }
    if options
        .values
        .keys()
        .any(|key| key.starts_with("--summary-"))
        && !(child && operation == "summary")
    {
        return Err("summary model options require thread summary".into());
    }
    if options.get("--token-file").is_some() && options.get("--owner-token-file").is_some() {
        return Err("choose a member capability file or an Owner token file".into());
    }
    if matches!(
        operation,
        "create" | "join" | "bind" | "assign" | "archive" | "reopen"
    ) && options.get("--token-file").is_some()
    {
        return Err("this operation requires Owner authentication".into());
    }
    for key in ["--token-file", "--owner-token-file", "--data-dir"] {
        if let Some(path) = options.get(key) {
            absolute(path, key)?;
        }
    }
    Ok(request)
}
fn absolute<'a>(value: &'a str, label: &str) -> Result<&'a Path, String> {
    let path = Path::new(value);
    if !path.is_absolute() {
        return Err(format!("{label} requires an absolute path"));
    }
    Ok(path)
}
fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW).mode(0o600);
    }
    options
}
pub(crate) fn token_file(path: &str) -> Result<String, String> {
    let mut options = private_options();
    let file = options
        .read(true)
        .open(path)
        .map_err(|_| "cannot open private token file".to_owned())?;
    let meta = file.metadata().map_err(|_| "cannot inspect token file")?;
    if !meta.is_file() {
        return Err("token file must be a private regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
            return Err("token file must be owned by this user with mode 0600".into());
        }
    }
    let mut token = String::new();
    file.take(8193)
        .read_to_string(&mut token)
        .map_err(|_| "cannot read token file")?;
    let token = token.trim();
    if token.is_empty() || token.len() > 8192 || token.chars().any(char::is_control) {
        return Err("invalid private token file".into());
    }
    Ok(token.into())
}
fn endpoint(options: &Options, request: &Request) -> Result<Url, String> {
    let mut url = base_url(options.get("--data-dir"), options.get("--base-url"))?;
    {
        let mut parts = url.path_segments_mut().map_err(|_| "invalid base URL")?;
        parts.pop_if_empty().extend(["api", "v1"]);
        if let Some(owner) = options.get("--origin-machine") {
            parts.extend(["peer-chat", owner]);
        }
        parts.push("channels");
        if let Some(scope) = &request.scope {
            parts.push(scope.channel_id());
            if let Some(child) = scope.thread_id() {
                parts.extend(["threads", child]);
            }
        }
        for suffix in &request.suffix {
            parts.push(suffix);
        }
    }
    if !request.query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(request.query.iter().map(|(k, v)| (k, v)));
    }
    Ok(url)
}
pub(crate) fn base_url(data_dir: Option<&str>, base_url: Option<&str>) -> Result<Url, String> {
    let data = data_dir
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("PHAROS_WEB_DATA_DIR").map(PathBuf::from))
        .or_else(|| std::env::var_os("PHAROS_DATA_DIR").map(PathBuf::from))
        .unwrap_or_else(super::default_data_dir);
    let base = base_url
        .map(str::to_owned)
        .or_else(|| std::env::var("PHAROS_BASE_URL").ok())
        .or_else(|| fs::read_to_string(data.join("public-base-url")).ok())
        .unwrap_or_else(|| "http://127.0.0.1:18790".into());
    let url = Url::parse(base.trim()).map_err(|_| "invalid base URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("base URL must be HTTP(S) without credentials, query or fragment".into());
    }
    Ok(url)
}
pub fn run(child: bool, args: Vec<String>) -> ExitCode {
    match execute(child, args) {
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
fn execute(child: bool, mut args: Vec<String>) -> Result<Value, (u8, String)> {
    if args.is_empty() {
        return Err((2, HELP.into()));
    }
    let operation = args.remove(0);
    if matches!(operation.as_str(), "--help" | "-h" | "help") {
        return Ok(json!({"usage":HELP}));
    }
    let options = Options::parse(&args).map_err(|e| (2, e))?;
    let mut request = prepare(child, &operation, &options).map_err(|e| (2, e))?;
    if child && matches!(operation.as_str(), "recent" | "read-all" | "summary") {
        return context::execute(&options, &request, &operation);
    }
    // Only after complete destination validation may we inspect user-selected files.
    if matches!(operation.as_str(), "send" | "reply") {
        let text = if let Some(text) = options.get("--text") {
            text.to_owned()
        } else {
            fs::read_to_string(options.get("--text-file").expect("validated text source"))
                .map_err(|_| (1, "cannot read text file".into()))?
        };
        if text.trim().is_empty() {
            return Err((2, "text must not be blank".into()));
        }
        request.body["text"] = json!(text);
    }
    let url = endpoint(&options, &request).map_err(|e| (2, e))?;
    let member = options
        .get("--token-file")
        .map(token_file)
        .transpose()
        .map_err(|e| (1, e))?;
    let owner = options
        .get("--owner-token-file")
        .map(token_file)
        .transpose()
        .map_err(|e| (1, e))?;
    let mut output: Option<File> = if request.save_capability {
        let path = options.get("--token-out").expect("validated token output");
        Some(private_options().write(true).create_new(true).open(path).map_err(|_|(1,"cannot reserve new private --token-out file; existing files are never overwritten".into()))?)
    } else {
        None
    };
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(30))
        .build();
    let mut http = agent.request(request.method, url.as_str());
    if let Some(token) = member.as_deref() {
        http = http.set("x-pharos-member-token", token);
    }
    if let Some(token) = owner.as_deref() {
        http = http.set("authorization", &format!("Bearer {token}"));
    }
    let response = if request.method == "GET" {
        http.call()
    } else {
        http.send_json(request.body)
    };
    let response = match response {
        Ok(response) => response,
        Err(ureq::Error::Status(code, response)) => {
            let value = response.into_json::<Value>().unwrap_or(Value::Null);
            let error = value["error"]["code"].as_str().unwrap_or("requestRejected");
            return Err((1, format!("HTTP {code}: {error}")));
        }
        Err(_) => {
            return Err((
                1,
                "HTTP transport failed; inspect the configured server address".into(),
            ));
        }
    };
    let mut value: Value = response
        .into_json()
        .map_err(|_| (1, "invalid API response".into()))?;
    if let Some(file) = output.as_mut() {
        let token = value
            .get("memberToken")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| (1, "capability response omitted the scoped token".into()))?;
        writeln!(file,"{token}").and_then(|_|file.sync_all()).map_err(|_|(1,"grant issued, but saving the capability failed; revoke this member's token before retrying".into()))?;
        if let Some(map) = value.as_object_mut() {
            map.remove("memberToken");
            map.insert("tokenFile".into(), json!(options.get("--token-out")));
        }
    }
    Ok(value)
}
