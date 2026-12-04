//! Hosted Thread HumanRequest client; never prints submitted answer bodies.
use crate::tenant_commands::{endpoint, read_session, request, validated_url};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, IsTerminal, Read},
    path::Path,
    process::ExitCode,
    time::Duration,
};
#[cfg(unix)]
use std::{fs::OpenOptions, os::unix::fs::{MetadataExt, OpenOptionsExt}};

const HELP: &str = "pharos human-request list|create|decide --base-url URL --origin ORIGIN --cookie-file ABS --tenant ID --channel ID [--thread ID] [--request ID] [--body-file ABS | --stdin true] [--idempotency-key KEY]";
const LIMIT: u64 = 65536;

pub fn run(args: Vec<String>) -> ExitCode {
    match execute(args) {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("human-request: {err}");
            ExitCode::FAILURE
        }
    }
}
fn opts(args: Vec<String>) -> Result<(String, HashMap<String, String>), String> {
    let mut i = args.into_iter();
    let op = i.next().ok_or(HELP)?;
    let mut out = HashMap::new();
    while let Some(k) = i.next() {
        if !k.starts_with("--") || out.contains_key(&k) {
            return Err("invalid or duplicate option".into());
        }
        let v = i.next().ok_or("missing option value")?;
        if v.starts_with("--") || v.is_empty() {
            return Err("missing option value".into());
        }
        out.insert(k, v);
    }
    let common = [
        "--base-url",
        "--origin",
        "--cookie-file",
        "--tenant",
        "--channel",
    ];
    let extra: &[&str] = match op.as_str() {
        "list" => &["--thread"],
        "create" => &["--thread", "--body-file", "--stdin", "--idempotency-key"],
        "decide" => &["--request", "--body-file", "--stdin", "--idempotency-key"],
        _ => return Err(HELP.into()),
    };
    if out
        .keys()
        .any(|k| !common.contains(&k.as_str()) && !extra.contains(&k.as_str()))
    {
        return Err("unknown option".into());
    }
    for k in common {
        if !out.contains_key(k) {
            return Err(format!("missing {k}"));
        }
    }
    for k in match op.as_str() {
        "create" => &["--thread", "--idempotency-key"][..],
        "decide" => &["--request", "--idempotency-key"][..],
        _ => &[][..],
    } {
        if !out.contains_key(*k) {
            return Err(format!("missing {k}"));
        }
    }
    if op != "list"
        && (out.contains_key("--body-file") == out.contains_key("--stdin")
            || out.get("--stdin").is_some_and(|x| x != "true"))
    {
        return Err("choose exactly one of --body-file or --stdin true".into());
    }
    Ok((op, out))
}
fn segment(s: &str) -> Result<&str, String> {
    if s.trim().is_empty()
        || s == "."
        || s == ".."
        || s.len() > 512
        || s.chars().any(char::is_control)
    {
        Err("invalid identifier".into())
    } else {
        Ok(s)
    }
}
fn body(file: Option<&str>) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    if let Some(file) = file {
        let p = Path::new(file);
        if !p.is_absolute() {
            return Err("body file must be absolute".into());
        }
        #[cfg(unix)]
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(p)
            .map_err(|_| "cannot open body file")?;
        #[cfg(unix)]
        let m = f.metadata().map_err(|_| "cannot inspect body file")?;
        #[cfg(unix)]
        if !m.is_file() || m.mode() & 0o7777 != 0o600 || m.uid() != unsafe { libc::geteuid() } {
            return Err("body file must be owned by the user and mode 0600".into());
        }
        #[cfg(windows)]
        let f = pharos_platform::open_private_file(p)
            .map_err(|_| "body file must be private".to_string())?;
        f.take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "cannot read body")?;
    } else {
        if io::stdin().is_terminal() {
            return Err("stdin must be piped".into());
        }
        io::stdin()
            .lock()
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "cannot read body")?;
    }
    if bytes.len() as u64 > LIMIT {
        return Err("body too large".into());
    }
    Ok(bytes)
}
fn parse_response(r: ureq::Response) -> Result<Value, String> {
    let mut b = Vec::new();
    r.into_reader()
        .take(LIMIT + 1)
        .read_to_end(&mut b)
        .map_err(|_| "invalid API response")?;
    if b.len() as u64 > LIMIT {
        return Err("API response too large".into());
    }
    serde_json::from_slice(&b).map_err(|_| "invalid API response".into())
}
fn projection(v: &Value, channel: &str) -> Result<Value, String> {
    let s = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .filter(|x| !x.is_empty())
            .ok_or_else(|| "invalid API response".to_owned())
    };
    if s("channelId")? != channel || s("sourceKind")? != "thread" {
        return Err("unsupported request source or channel".into());
    }
    let id = s("id")?;
    let thread = s("threadId")?;
    let state = s("state")?;
    let rev = v
        .get("revision")
        .and_then(Value::as_i64)
        .filter(|x| *x > 0)
        .ok_or("invalid API response")?;
    Ok(
        json!({"id":id,"channelId":channel,"threadId":thread,"revision":rev,"state":state,"delivery":v.get("delivery"),"kind":v.get("kind"),"question":v.get("question"),"options":v.get("options")}),
    )
}
fn execute(args: Vec<String>) -> Result<Value, String> {
    let (op, o) = opts(args)?;
    let get = |k: &str| {
        o.get(k)
            .map(String::as_str)
            .ok_or_else(|| format!("missing {k}"))
    };
    let base = validated_url(get("--base-url")?, false)?;
    let origin = validated_url(get("--origin")?, true)?;
    let file = Path::new(get("--cookie-file")?);
    if !file.is_absolute() {
        return Err("cookie file must be absolute".into());
    }
    let session = read_session(file, &base, &origin)?;
    let tenant = segment(get("--tenant")?)?;
    let channel = segment(get("--channel")?)?;
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(30))
        .build();
    let root = ["api", "v1", "tenants", tenant, "channels", channel];
    let list = || -> Result<Vec<Value>, String> {
        let mut s = root.to_vec();
        s.push("human-requests");
        let mut url = endpoint(&base, &s)?;
        if let Some(t) = o.get("--thread") {
            url.query_pairs_mut().append_pair("threadId", segment(t)?);
        }
        let v = parse_response(request(
            &agent,
            "GET",
            url,
            &origin,
            Some(&session),
            None,
            None,
        )?)?;
        v.get("requests")
            .and_then(Value::as_array)
            .cloned()
            .ok_or("invalid API response".into())
    };
    if op == "list" {
        let mut rows = Vec::new();
        for v in list()? {
            if v.get("sourceKind").and_then(Value::as_str) == Some("thread") {
                rows.push(projection(&v, channel)?);
            }
        }
        return Ok(json!({"requests":rows}));
    }
    let key = segment(get("--idempotency-key")?)?;
    let b = body(o.get("--body-file").map(String::as_str))?;
    let mut s = root.to_vec();
    if op == "create" {
        let parsed: pharos_api::human_requests::CreateRequest =
            serde_json::from_slice(&b).map_err(|_| "invalid create body")?;
        let b = serde_json::to_value(parsed).map_err(|_| "invalid create body")?;
        let thread = segment(get("--thread")?)?;
        s.extend(["threads", thread, "human-requests"]);
        let v = parse_response(request(
            &agent,
            "POST",
            endpoint(&base, &s)?,
            &origin,
            Some(&session),
            Some(b),
            Some(key),
        )?).map_err(|_| "invalid API response; outcome may be unknown")?;
        let row = projection(v.get("request").ok_or("invalid API response; outcome may be unknown")?, channel)
            .map_err(|_| "invalid API response; outcome may be unknown")?;
        if row["threadId"] != thread {
            return Err("invalid API response; outcome may be unknown".into());
        }
        Ok(json!({"request":row}))
    } else {
        let parsed: pharos_api::human_requests::DecideRequest =
            serde_json::from_slice(&b).map_err(|_| "invalid decision body")?;
        let revision = parsed.revision;
        let b = serde_json::to_value(parsed).map_err(|_| "invalid decision body")?;
        let submitted_answer = b.get("answer").cloned().ok_or("invalid decision body")?;
        let id = segment(get("--request")?)?;
        let matches: Vec<Value> = list()?
            .into_iter()
            .filter(|v| v.get("id").and_then(Value::as_str) == Some(id))
            .collect();
        if matches.len() != 1 {
            return Err("request not found or ambiguous".into());
        }
        let row = projection(&matches[0], channel)?;
        s.extend(["human-requests", id, "decisions"]);
        let v = parse_response(request(
            &agent,
            "POST",
            endpoint(&base, &s)?,
            &origin,
            Some(&session),
            Some(b),
            Some(key),
        )?).map_err(|_| "invalid API response; outcome may be unknown")?;
        let d = v.get("decision").ok_or("invalid API response; outcome may be unknown")?;
        if d.get("requestId").and_then(Value::as_str) != Some(id)
            || d.get("revision").and_then(Value::as_i64) != Some(revision)
            || d.get("answer") != Some(&submitted_answer)
        {
            return Err("invalid API response; outcome may be unknown".into());
        }
        let did = d
            .get("id")
            .and_then(Value::as_str)
            .filter(|x| !x.is_empty())
            .ok_or("invalid API response; outcome may be unknown")?;
        let delivery = d
            .get("delivery")
            .and_then(Value::as_str)
            .filter(|x| matches!(*x, "pending" | "acknowledged"))
            .ok_or("invalid API response; outcome may be unknown")?;
        Ok(
            json!({"id":did,"requestId":id,"channelId":channel,"threadId":row["threadId"],"revision":revision,"delivery":delivery}),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn human_cli_rejects_bad_options_and_paths() {
        assert!(opts(vec!["list".into(), "--x".into(), "1".into()]).is_err());
        assert!(segment("..").is_err());
        assert!(segment("a/b").is_ok());
    }
    #[test]
    fn human_cli_rejects_foreign_sources() {
        let v = json!({"channelId":"c","sourceKind":"feedback"});
        assert!(projection(&v, "c").is_err());
    }
    #[cfg(unix)]
    #[test]
    fn human_cli_rejects_nonprivate_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("body.json");
        std::fs::write(&p, b"{}").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(body(p.to_str()).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn human_cli_reads_private_file_and_refuses_hardlinks() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("body.json");
        let mut f = pharos_platform::create_private_file(&p).unwrap();
        f.write_all(b"{}").unwrap();
        assert_eq!(body(p.to_str()).unwrap(), b"{}");
        let link = dir.path().join("second");
        std::fs::hard_link(&p, &link).unwrap();
        assert!(body(p.to_str()).is_err());
    }
}
