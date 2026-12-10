//! Cookie-authenticated tenant commands; separate from owner capabilities.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};
use url::Url;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

#[cfg(unix)]
fn create_private(path: &Path) -> io::Result<std::fs::File> {
    OpenOptions::new().write(true).create_new(true).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW).open(path)
}
#[cfg(windows)]
fn create_private(path: &Path) -> io::Result<std::fs::File> {
    pharos_platform::create_private_file(path)
}
#[cfg(unix)]
fn open_cookie(path: &Path) -> Result<std::fs::File, String> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path).map_err(|_| "cannot open cookie file")?;
    let m = file.metadata().map_err(|_| "cannot inspect cookie file")?;
    if !m.is_file() || m.mode() & 0o777 != 0o600 || m.uid() != unsafe { libc::geteuid() } || m.nlink() != 1 {
        return Err("cookie file must be owned by the user and mode 0600".into());
    }
    Ok(file)
}
#[cfg(windows)]
fn open_cookie(path: &Path) -> Result<std::fs::File, String> {
    pharos_platform::open_private_file(path).map_err(|_| "cannot open private cookie file".into())
}
#[cfg(unix)]
pub(crate) fn sync_directory(path: &Path) -> io::Result<()> { std::fs::File::open(path)?.sync_all() }
#[cfg(windows)]
pub(crate) fn sync_directory(_path: &Path) -> io::Result<()> { Ok(()) }

pub const HELP: &str = "pharos identity login|status|logout --base-url URL --origin ORIGIN --cookie-file ABS [--method device|password --email EMAIL]; pharos project list|create|attach --base-url URL --origin ORIGIN --cookie-file ABS --tenant ID [--name NAME --host HOST --path ABS --idempotency-key KEY | --project ID --host HOST --path ABS]. Device login is the default; password login requires --method password and piped stdin.";

pub fn run(identity: bool, args: Vec<String>) -> ExitCode {
    match execute(identity, args) {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(1)
        }
    }
}
pub(crate) fn execute(identity: bool, mut args: Vec<String>) -> Result<Value, String> {
    if args.is_empty() {
        return Err(HELP.into());
    }
    let op = args.remove(0);
    let mut opts = HashMap::new();
    let mut iter = args.into_iter();
    while let Some(key) = iter.next() {
        if !key.starts_with("--") || opts.contains_key(&key) {
            return Err("invalid or duplicate option".into());
        }
        let value = iter.next().ok_or("missing option value")?;
        if value.starts_with("--") {
            return Err("missing option value".into());
        }
        opts.insert(key, value);
    }
    let get = |key: &str| -> Result<&str, String> {
        opts.get(key)
            .map(String::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("missing {key}"))
    };
    let base = validated_url(get("--base-url")?, false)?;
    let origin = validated_url(get("--origin")?, true)?;
    let file = Path::new(get("--cookie-file")?);
    if !file.is_absolute() {
        return Err("cookie file must be absolute".into());
    }
    let allowed: &[&str] = match (identity, op.as_str()) {
        (true, "login") => &[
            "--base-url",
            "--origin",
            "--cookie-file",
            "--email",
            "--method",
        ],
        (true, "logout" | "status") => &["--base-url", "--origin", "--cookie-file"],
        (false, "list") => &["--base-url", "--origin", "--cookie-file", "--tenant"],
        (false, "create") => &[
            "--base-url",
            "--origin",
            "--cookie-file",
            "--tenant",
            "--name",
            "--host",
            "--path",
            "--idempotency-key",
        ],
        (false, "attach") => &[
            "--base-url",
            "--origin",
            "--cookie-file",
            "--tenant",
            "--project",
            "--host",
            "--path",
        ],
        _ => return Err(HELP.into()),
    };
    if opts.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err("unknown option".into());
    }
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(30))
        .build();
    if identity
        && op == "login"
        && opts.get("--method").map(String::as_str).unwrap_or("device") == "device"
    {
        if opts.contains_key("--email") {
            return Err("email is only used with --method password".into());
        }
        return device_login(&agent, &base, &origin, file);
    }
    if identity && op == "login" {
        if opts.get("--method").map(String::as_str) != Some("password") {
            return Err("unknown login method".into());
        }
        let email = get("--email")?;
        if io::stdin().is_terminal() {
            return Err("pipe password through stdin; interactive input is not supported".into());
        }
        let mut password = String::new();
        io::stdin()
            .take(4097)
            .read_to_string(&mut password)
            .map_err(|_| "cannot read password")?;
        if password.len() > 4096 {
            return Err("password too long".into());
        }
        let password = password
            .strip_suffix("\n")
            .map(|s| s.strip_suffix("\r").unwrap_or(s))
            .unwrap_or(&password);
        if password.is_empty() {
            return Err("empty password".into());
        }
        // Reserve before contacting the server, so an existing session is never overwritten.
        let mut output = create_private(file)
            .map_err(|_| "cannot reserve private cookie file")?;
        let result = (|| -> Result<(), String> {
            let response = request(
                &agent,
                "POST",
                endpoint(&base, &["auth", "sign-in", "email"])?,
                &origin,
                None,
                Some(json!({"email":email,"password":password})),
                None,
            )?;
            let cookie = response
                .all("Set-Cookie")
                .into_iter()
                .filter_map(|s| s.split(';').next())
                .find(|s| {
                    s.starts_with("better-auth.session_token=")
                        || s.starts_with("__Secure-better-auth.session_token=")
                })
                .ok_or("login response did not include a session cookie")?;
            let data = json!({"version":1,"authKind":"cookie","base":base.as_str(), "origin":origin.as_str(), "cookie":cookie});
            if output
                .write_all(data.to_string().as_bytes())
                .and_then(|_| output.sync_all())
                .is_err()
            {
                let _ = request(
                    &agent,
                    "POST",
                    endpoint(&base, &["auth", "sign-out"])?,
                    &origin,
                    Some(cookie),
                    Some(json!({})),
                    None,
                );
                return Err("cannot save session; server revocation attempted".into());
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(file);
        }
        result?;
        return Ok(json!({"authenticated":true}));
    }
    let session = read_session(file, &base, &origin)?;
    if identity && op == "status" {
        let principal: Value = request(
            &agent,
            "GET",
            endpoint(&base, &["api", "v1", "me"])?,
            &origin,
            Some(&session),
            None,
            None,
        )?
        .into_json()
        .map_err(|_| "invalid identity response")?;
        let listing: Value = request(
            &agent,
            "GET",
            endpoint(&base, &["api", "v1", "tenants"])?,
            &origin,
            Some(&session),
            None,
            None,
        )?
        .into_json()
        .map_err(|_| "invalid tenant response")?;
        let tenants = listing
            .get("tenants")
            .and_then(Value::as_array)
            .ok_or("invalid tenant response")?;
        let id = principal
            .get("id")
            .and_then(Value::as_str)
            .ok_or("invalid identity response")?;
        let tenants = tenants.iter().map(|t| {
            Ok(json!({"tenantId": t.get("tenantId").and_then(Value::as_str).ok_or("invalid tenant response")?, "orgId": t.get("orgId").and_then(Value::as_str).ok_or("invalid tenant response")?}))
        }).collect::<Result<Vec<Value>, String>>()?;
        return Ok(json!({"principal": {"id":id}, "tenants": tenants}));
    }
    if identity {
        request(
            &agent,
            "POST",
            endpoint(&base, &["auth", "sign-out"])?,
            &origin,
            Some(&session),
            Some(json!({})),
            None,
        )?;
        fs::remove_file(file)
            .map_err(|_| "session revoked, but local cookie file could not be removed")?;
        return Ok(json!({"authenticated":false}));
    }
    let tenant = get("--tenant")?;
    let mut segments = vec!["api", "v1", "tenants", tenant, "projects"];
    let method = match op.as_str() {
        "list" => "GET",
        "attach" => "PUT",
        _ => "POST",
    };
    let body = if op == "list" {
        None
    } else {
        let path = get("--path")?;
        if !Path::new(path).is_absolute() || path.contains('\0') {
            return Err("checkout path must be absolute".into());
        }
        if op == "attach" {
            segments.push(get("--project")?);
            segments.push("locations");
        }
        let location = json!({"hostId": get("--host")?, "path":path});
        Some(if op == "create" {
            json!({"name": get("--name")?, "location": location})
        } else {
            location
        })
    };
    let response = request(
        &agent,
        method,
        endpoint(&base, &segments)?,
        &origin,
        Some(&session),
        body,
        if op == "create" {
            Some(get("--idempotency-key")?)
        } else {
            None
        },
    )?;
    response
        .into_json()
        .map_err(|_| "invalid API response".into())
}
pub(crate) fn validated_url(value: &str, origin: bool) -> Result<Url, String> {
    let mut url = Url::parse(value).map_err(|_| "invalid URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("invalid URL".into());
    }
    if url.scheme() == "http"
        && !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
    {
        return Err("HTTP is only allowed on loopback".into());
    }
    if origin && url.path() != "/" {
        return Err("origin must not contain a path".into());
    }
    if url.path() != "/" {
        return Err("base URL must not contain a path".into());
    }
    url.set_path("");
    Ok(url)
}
pub(crate) fn endpoint(base: &Url, segments: &[&str]) -> Result<Url, String> {
    let mut url = base.clone();
    url.path_segments_mut()
        .map_err(|_| "invalid base URL")?
        .clear()
        .extend(segments);
    Ok(url)
}
fn device_login(
    agent: &ureq::Agent,
    base: &Url,
    origin: &Url,
    file: &Path,
) -> Result<Value, String> {
    device_login_controlled(agent, base, origin, file,
        |uri, user| { eprintln!("Open {uri} and enter code {user}"); crate::node_onboarding::open_browser(uri); },
        &std::sync::Mutex::new(false))
}

pub(crate) const AUTH_CLEANUP_FAILED: &str = "Temporary login cleanup or revocation failed";

pub(crate) fn device_login_controlled(
    agent: &ureq::Agent, base: &Url, origin: &Url, file: &Path,
    notice: impl FnOnce(&str, &str), cancelled: &std::sync::Mutex<bool>,
) -> Result<Value, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = file.parent().ok_or("invalid session path")?;
    let stage = parent.join(format!(".pharos-auth-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut output = create_private(&stage).map_err(|_| "cannot reserve private session file")?;
    let result = (|| -> Result<(), String> {
        let code: Value = request(
            agent,
            "POST",
            endpoint(base, &["auth", "device", "code"])?,
            origin,
            None,
            Some(json!({"client_id":"pharos-cli"})),
            None,
        )?
        .into_json()
        .map_err(|_| "invalid device authorization response")?;
        let device = code["device_code"]
            .as_str()
            .ok_or("invalid device authorization response")?;
        let user = code["user_code"]
            .as_str()
            .ok_or("invalid device authorization response")?;
        let uri = code["verification_uri"]
            .as_str()
            .ok_or("invalid device authorization response")?;
        let verify = Url::parse(uri).map_err(|_| "invalid verification URL")?;
        if verify.origin() != base.origin()
            || !verify.username().is_empty()
            || verify.password().is_some()
            || verify.query().is_some()
            || verify.fragment().is_some()
            || user.is_empty()
            || user.len() > 64
            || !user.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err("verification URL belongs to another server".into());
        }
        let expires = code["expires_in"]
            .as_u64()
            .filter(|x| *x > 0 && *x <= 1800)
            .ok_or("invalid device expiry")?;
        let mut interval = code["interval"]
            .as_u64()
            .filter(|x| *x > 0 && *x <= 60)
            .ok_or("invalid device interval")?;
        notice(uri, user);
        let deadline = std::time::Instant::now() + Duration::from_secs(expires);
        loop {
            if std::time::Instant::now() + Duration::from_secs(interval) >= deadline {
                return Err("device authorization expired".into());
            }
            for _ in 0..interval * 10 {
                if *cancelled.lock().map_err(|_| "device authorization cancelled")? { return Err("device authorization cancelled".into()); }
                std::thread::sleep(Duration::from_millis(100));
            }
            let req = agent
                .post(endpoint(base, &["auth", "device", "token"])?.as_str())
                .set("Origin", &origin.origin().ascii_serialization());
            match req.send_json(json!({"grant_type":"urn:ietf:params:oauth:grant-type:device_code","device_code":device,"client_id":"pharos-cli"})) {
                Ok(response) => {
                    let result:Value=response.into_json().map_err(|_|"invalid device token response")?;
                    let token=result["access_token"].as_str().filter(|s|!s.is_empty() && !s.starts_with("phn1_") && !s.contains(['\r','\n'])).ok_or("invalid user session")?;
                    let data=json!({"version":1,"authKind":"userBearer","base":base.as_str(),"origin":origin.as_str(),"accessToken":token});
                    let saved = (|| -> Result<(), String> {
                        output.write_all(data.to_string().as_bytes()).and_then(|_|output.sync_all()).map_err(|_| "cannot save user session")?;
                        let guard = cancelled.lock().map_err(|_| "device authorization cancelled")?;
                        if *guard { return Err("device authorization cancelled".into()); }
                        // Same-directory hard link is atomic and never replaces an existing session.
                        fs::hard_link(&stage, file).map_err(|_| "cannot publish user session")?;
                        if fs::remove_file(&stage).and_then(|_| sync_directory(parent)).is_err() {
                            let _ = fs::remove_file(file);
                            return Err("cannot finish user session publication".into());
                        }
                        Ok(())
                    })();
                    if saved.is_err() {
                        let removed = match fs::remove_file(&stage) { Ok(()) => true, Err(e) => e.kind() == std::io::ErrorKind::NotFound };
                        let session=format!("Bearer {token}");
                        let revoked=request(agent,"POST",endpoint(base,&["auth","sign-out"])?,origin,Some(&session),Some(json!({})),None).is_ok();
                        if !removed || !revoked { return Err(AUTH_CLEANUP_FAILED.into()); }
                    }
                    saved?;
                    return Ok(());
                },
                Err(ureq::Error::Status(_,response)) => { let value:Value=response.into_json().unwrap_or(Value::Null); match value["error"].as_str().unwrap_or("") { "authorization_pending" => (), "slow_down" => interval=(interval+5).min(60), "access_denied" => return Err("device authorization denied".into()), "expired_token" => return Err("device authorization expired".into()), _ => return Err("device authorization rejected".into()) } },
                Err(_) => return Err("device authorization transport failed".into()),
            }
        }
    })();
    if let Err(e) = fs::remove_file(&stage) {
        if e.kind() != std::io::ErrorKind::NotFound { return Err(AUTH_CLEANUP_FAILED.into()); }
    }
    result?;
    Ok(json!({"authenticated":true}))
}
pub(crate) fn read_session(file: &Path, base: &Url, origin: &Url) -> Result<String, String> {
    let input = open_cookie(file)?;
    let mut data = Vec::new();
    input
        .take(16385)
        .read_to_end(&mut data)
        .map_err(|_| "cannot read cookie file")?;
    if data.len() > 16384 {
        return Err("invalid cookie file".into());
    }
    let value: Value = serde_json::from_slice(&data).map_err(|_| "invalid cookie file")?;
    if value["base"] != base.as_str() || value["origin"] != origin.as_str() {
        return Err("cookie file belongs to a different server or origin".into());
    }
    if value.get("version").is_some() && value["version"] != 1 {
        return Err("unsupported session file version".into());
    }
    match value
        .get("authKind")
        .and_then(Value::as_str)
        .unwrap_or("cookie")
    {
        "cookie" => Ok(value["cookie"]
            .as_str()
            .filter(|s| !s.contains(['\r', '\n']))
            .ok_or("invalid cookie")?
            .to_owned()),
        "userBearer" => {
            let token = value["accessToken"]
                .as_str()
                .filter(|s| !s.is_empty() && !s.starts_with("phn1_") && !s.contains(['\r', '\n']))
                .ok_or("invalid user session")?;
            Ok(format!("Bearer {token}"))
        }
        _ => Err("unsupported session kind".into()),
    }
}
pub(crate) fn request(
    agent: &ureq::Agent,
    method: &str,
    url: Url,
    origin: &Url,
    cookie: Option<&str>,
    body: Option<Value>,
    key: Option<&str>,
) -> Result<ureq::Response, String> {
    let mut req = agent
        .request(method, url.as_str())
        .set("Origin", origin.origin().ascii_serialization().as_str());
    if let Some(cookie) = cookie {
        req = if cookie.starts_with("Bearer ") {
            req.set("Authorization", cookie)
        } else {
            req.set("Cookie", cookie)
        };
    }
    if let Some(key) = key {
        if key.contains(['\r', '\n']) {
            return Err("invalid idempotency key".into());
        }
        req = req.set("Idempotency-Key", key);
    }
    let response = match body {
        Some(body) => req.send_json(body),
        None => req.call(),
    };
    match response {
        Ok(response) if (200..300).contains(&response.status()) => Ok(response),
        Ok(response) => Err(format!("HTTP {}", response.status())),
        Err(ureq::Error::Status(code, _)) => Err(format!("HTTP {code}")),
        Err(_) => Err("HTTP transport failed; outcome may be unknown".into()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn node_policy_show_exposes_the_effective_file() {
        let dir = std::env::temp_dir().join(format!("pharos-policy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("policy.json");
        let value = execute_node_policy(vec![
            "show".into(),
            "--policy-file".into(),
            file.display().to_string(),
        ])
        .unwrap();
        assert_eq!(value["policyFile"], file.to_string_lossy().as_ref());
        // The hint only appears when the command cannot prove it targets the
        // Node's own file, i.e. an explicit --policy-file was not given.
        assert!(value["hint"].is_null());
    }

    #[test]
    fn node_policy_path_follows_the_node_home() {
        // An absolute home on this platform, not a POSIX-only literal: a Windows
        // path without a drive prefix is not absolute and falls back to the user
        // profile, which is a different code path.
        let home = std::env::temp_dir();
        let expected = home.join("config").join("pharos").join("node-policy.json");
        assert_eq!(
            default_node_policy_path_for(Some(home.as_os_str())).unwrap(),
            expected
        );
        let relative = std::ffi::OsStr::new("node-home");
        assert!(default_node_policy_path_for(Some(relative)).unwrap().ends_with(".config/pharos/node-policy.json"));
    }


    use super::*;
    #[test]
    fn destinations_are_bound_to_exact_safe_origins() {
        assert!(validated_url("http://example.com", false).is_err());
        assert!(validated_url("https://example.com/path", false).is_err());
        assert!(validated_url("https://example.com/?x=1", true).is_err());
        assert!(validated_url("http://127.0.0.1:1234", false).is_ok());
        let base = validated_url("https://example.com", false).unwrap();
        let url = endpoint(&base, &["api", "a/b"]).unwrap();
        assert_eq!(url.path(), "/api/a%2Fb");
    }
    #[cfg(unix)]
    #[test]
    fn cookie_is_bound_to_base_origin_and_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session");
        let base = validated_url("http://127.0.0.1:1111", false).unwrap();
        let origin = validated_url("http://127.0.0.1:2222", true).unwrap();
        fs::write(&path, json!({"base":base.as_str(),"origin":origin.as_str(),"cookie":"better-auth.session_token=synthetic"}).to_string()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read_session(&path, &base, &origin).is_ok());
        let other = validated_url("http://127.0.0.1:3333", false).unwrap();
        assert!(read_session(&path, &other, &origin).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_session(&path, &base, &origin).is_err());
    }
    #[test]
    fn redirect_never_forwards_cookie() {
        use std::net::TcpListener;
        use std::thread;
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let target_addr = target.local_addr().unwrap();
        let source = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = source.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = source.accept().unwrap();
            let mut bytes = [0; 4096];
            let n = stream.read(&mut bytes).unwrap();
            let text = String::from_utf8_lossy(&bytes[..n]);
            assert!(text.contains("Origin: http://127.0.0.1:7777"));
            write!(stream, "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/stolen\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let agent = ureq::AgentBuilder::new().redirects(0).build();
        let origin = validated_url("http://127.0.0.1:7777", true).unwrap();
        let url = Url::parse(&format!("http://{addr}/test")).unwrap();
        assert!(
            request(
                &agent,
                "GET",
                url,
                &origin,
                Some("session=synthetic"),
                None,
                None
            )
            .is_err()
        );
        server.join().unwrap();
        assert!(matches!(target.accept(), Err(ref e) if e.kind() == io::ErrorKind::WouldBlock));
    }
    #[cfg(unix)]
    #[test]
    fn rejects_unknown_and_duplicate_flags_before_transport() {
        let args = |items: &[&str]| items.iter().map(|s| s.to_string()).collect();
        assert!(
            execute(
                false,
                args(&[
                    "list",
                    "--base-url",
                    "http://127.0.0.1:1",
                    "--origin",
                    "http://127.0.0.1:2",
                    "--cookie-file",
                    "/tmp/not-read",
                    "--tenant",
                    "a",
                    "--owner-token-file",
                    "/tmp/not-read"
                ])
            )
            .unwrap_err()
            .contains("unknown option")
        );
        assert!(
            execute(false, args(&["list", "--tenant", "a", "--tenant", "b"]))
                .unwrap_err()
                .contains("duplicate")
        );
    }
    #[cfg(unix)]
    #[test]
    fn status_returns_only_identity_and_tenants() {
        use std::os::unix::fs::PermissionsExt;
        use std::{net::TcpListener, thread};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            for body in [
                r#"{"id":"person","token":"must-not-escape"}"#,
                r#"{"tenants":[{"tenantId":"t1","orgId":"o1","token":"hidden"}]}"#,
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut input = [0; 4096];
                stream.read(&mut input).unwrap();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session");
        let normalized = validated_url(&base, false).unwrap();
        let origin = validated_url("http://127.0.0.1:5173", true).unwrap();
        fs::write(&file, json!({"base":normalized.as_str(),"origin":origin.as_str(),"cookie":"session=synthetic"}).to_string()).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let args = vec![
            "status".into(),
            "--base-url".into(),
            base,
            "--origin".into(),
            origin.as_str().into(),
            "--cookie-file".into(),
            file.to_str().unwrap().into(),
        ];
        let result = execute(true, args).unwrap();
        server.join().unwrap();
        assert_eq!(
            result,
            json!({"principal":{"id":"person"},"tenants":[{"tenantId":"t1","orgId":"o1"}]})
        );
    }
    #[cfg(unix)]
    #[test]
    fn user_session_rejects_machine_credentials() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session");
        let base = validated_url("http://127.0.0.1:1111", false).unwrap();
        let origin = validated_url("http://127.0.0.1:2222", true).unwrap();
        fs::write(&path,json!({"version":1,"authKind":"userBearer","base":base.as_str(),"origin":origin.as_str(),"accessToken":"synthetic-user"}).to_string()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            read_session(&path, &base, &origin).unwrap(),
            "Bearer synthetic-user"
        );
        fs::write(&path,json!({"version":1,"authKind":"userBearer","base":base.as_str(),"origin":origin.as_str(),"accessToken":"phn1_not-a-user"}).to_string()).unwrap();
        assert!(read_session(&path, &base, &origin).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn node_private_file_rejects_symlink_and_insecure_mode() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("key");
        fs::write(&file, [7u8; 32]).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(private_read(&file, true).unwrap(), vec![7; 32]);
        let link = dir.path().join("link");
        symlink(&file, &link).unwrap();
        assert!(private_read(&link, true).is_err());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(private_read(&file, true).is_err());
    }
}

/// Node enrollment is separate from legacy peer pairing.
pub fn run_node(args: Vec<String>) -> ExitCode {
    match execute_node(args) {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(1)
        }
    }
}
pub(crate) fn execute_node(mut args: Vec<String>) -> Result<Value, String> {
    use base64::Engine;
    use ed25519_dalek::Signer;
    if args.is_empty() {
        return Err(
            "node enroll|status|reverify|revoke|policy|connect requires explicit server, origin, tenant and private files or local policy options"
                .into(),
        );
    }
    let op = args.remove(0);
    if op == "agent" {
        return crate::agent_onboarding::execute(&args);
    }
    if op == "policy" {
        return execute_node_policy(args);
    }
    if op == "connect" {
        return crate::node_onboarding::connect(args);
    }
    let mut opts = HashMap::new();
    let mut it = args.into_iter();
    while let Some(k) = it.next() {
        if !k.starts_with("--") || opts.contains_key(&k) {
            return Err("invalid or duplicate option".into());
        }
        let v = it.next().ok_or("missing option value")?;
        if v.starts_with("--") {
            return Err("missing option value".into());
        }
        opts.insert(k, v);
    }
    let get = |k: &str| -> Result<&str, String> {
        opts.get(k)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("missing {k}"))
    };
    let allowed: &[&str] = match op.as_str() {
        "enroll" => &[
            "--base-url",
            "--origin",
            "--cookie-file",
            "--tenant",
            "--node-dir",
            "--device-file",
        ],
        "status" => &["--base-url", "--origin", "--tenant", "--device-file"],
        "reverify" => &[
            "--base-url",
            "--origin",
            "--tenant",
            "--device-file",
            "--node-dir",
            "--out",
        ],
        "revoke" => &[
            "--base-url",
            "--origin",
            "--cookie-file",
            "--tenant",
            "--device-file",
            "--node-id",
        ],
        _ => return Err("unknown node operation".into()),
    };
    if opts.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err("unknown option".into());
    }
    let base = validated_url(get("--base-url")?, false)?;
    let origin = validated_url(get("--origin")?, true)?;
    if base.origin() != origin.origin() {
        return Err("server and origin must match for Node enrollment".into());
    }
    let tenant = get("--tenant")?;
    let device = Path::new(opts.get("--device-file").map(String::as_str).unwrap_or(""));
    if op == "revoke" && opts.contains_key("--node-id") && opts.contains_key("--device-file") {
        return Err("choose node-id or device-file".into());
    }
    if !(op == "revoke" && opts.contains_key("--node-id")) && !device.is_absolute() {
        return Err("device file must be absolute".into());
    }
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(30))
        .build();
    if op == "enroll" {
        let cookie = read_session(Path::new(get("--cookie-file")?), &base, &origin)?;
        let node_dir = Path::new(get("--node-dir")?);
        if !node_dir.is_absolute() {
            return Err("node directory must be absolute".into());
        }
        let identity: Value =
            serde_json::from_slice(&private_read(&node_dir.join("node-identity.json"), false)?)
                .map_err(|_| "invalid node identity")?;
        let local = identity["deviceId"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or("invalid node identity")?;
        let public = identity["signingPublicKeyB64"]
            .as_str()
            .ok_or("invalid node identity")?;
        let bytes = private_read(&node_dir.join("signing.key"), true)?;
        let raw: [u8; 32] = bytes.try_into().map_err(|_| "invalid node signing key")?;
        let signing = ed25519_dalek::SigningKey::from_bytes(&raw);
        if base64::engine::general_purpose::STANDARD.encode(signing.verifying_key().as_bytes())
            != public
        {
            return Err("node identity and key mismatch".into());
        }
        #[cfg(windows)]
        let parent_dir = pharos_platform::PrivateDirectory::open(device.parent().ok_or("invalid device path")?)
            .map_err(|_| "device parent directory must be private")?;
        #[cfg(windows)]
        let device_name = device.file_name().and_then(|v| v.to_str()).ok_or("invalid device name")?;
        #[cfg(windows)]
        let mut reserved = Some(parent_dir.create_file(device_name).map_err(|_| "cannot reserve private device file")?);
        #[cfg(unix)]
        let _out = create_private(device).map_err(|_| "cannot reserve private device file")?;
        let mut receipt_name = device.as_os_str().to_os_string();
        receipt_name.push(".enrollment-pending");
        let receipt_path = std::path::PathBuf::from(receipt_name);
        let mut uncertain = false;
        let result = (|| -> Result<Value, String> {
            let me: Value = request(
                &agent,
                "GET",
                endpoint(&base, &["api", "v1", "me"])?,
                &origin,
                Some(&cookie),
                None,
                None,
            )?
            .into_json()
            .map_err(|_| "invalid identity response")?;
            let principal = me["id"].as_str().ok_or("invalid identity response")?;
            let challenge: Value = request(
                &agent,
                "POST",
                endpoint(
                    &base,
                    &["api", "v1", "tenants", tenant, "nodes", "challenges"],
                )?,
                &origin,
                Some(&cookie),
                Some(json!({})),
                None,
            )?
            .into_json()
            .map_err(|_| "invalid challenge")?;
            let proof = pharos_protocol::node_enrollment::EnrollmentProof {
                version: 1,
                server_origin: base.origin().ascii_serialization(),
                tenant: tenant.into(),
                principal: principal.into(),
                challenge_id: challenge["challengeId"]
                    .as_str()
                    .ok_or("invalid challenge")?
                    .into(),
                nonce: challenge["nonce"]
                    .as_str()
                    .ok_or("invalid challenge")?
                    .into(),
                expires_at: challenge["expiresAt"].as_i64().ok_or("invalid challenge")?,
                local_node_id: local.into(),
                public_key: hex::encode(signing.verifying_key().as_bytes()),
            };
            let signature = hex::encode(
                signing
                    .sign(&proof.canonical_bytes().map_err(|_| "invalid proof")?)
                    .to_bytes(),
            );
            // Persist the identity before sending: a lost reply may still mean the
            // server committed the binding. Never silently retry that operation.
            let receipt = json!({"state":"enrollment_uncertain","base":base.as_str(),"origin":origin.as_str(),"tenant":tenant,"nodeId":format!("ed25519:{}", proof.public_key)});
            #[cfg(unix)]
            let mut receipt_file = create_private(&receipt_path)
                .map_err(|_| "cannot reserve enrollment recovery receipt")?;
            #[cfg(windows)]
            let mut receipt_file = parent_dir.create_file(&format!("{device_name}.enrollment-pending"))
                .map_err(|_| "cannot reserve enrollment recovery receipt")?;
            receipt_file
                .write_all(receipt.to_string().as_bytes())
                .and_then(|_| receipt_file.sync_all())
                .map_err(|_| "cannot persist enrollment recovery receipt")?;
            uncertain = true;
            let response: Value = request(
                &agent,
                "POST",
                endpoint(
                    &base,
                    &["api", "v1", "tenants", tenant, "nodes", "enrollments"],
                )?,
                &origin,
                Some(&cookie),
                Some(json!({"proof":proof,"signature":signature})),
                None,
            )?
            .into_json()
            .map_err(|_| "invalid enrollment response")?;
            let token = response["credential"]
                .as_str()
                .filter(|s| s.starts_with("phn1_") && s.len() <= 512 && !s.contains(['\r', '\n']))
                .ok_or("invalid enrollment response")?;
            let node = response["nodeId"]
                .as_str()
                .ok_or("invalid enrollment response")?;
            if node != format!("ed25519:{}", proof.public_key) {
                return Err("server returned a mismatched node identity".into());
            }
            let data = json!({"bindingVersion":1,"base":base.as_str(),"origin":origin.as_str(),"tenant":tenant,"nodeId":node,"localNodeId":local,"credential":token});
            // The reserved destination and pending receipt fence concurrent or
            // interrupted enrollments. Publish complete credentials atomically.
            #[cfg(unix)]
            {
                let mut random = [0u8; 16];
                std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut random)).map_err(|_| "device save failed; enrollment may exist")?;
                let parent = device.parent().ok_or("invalid device path")?;
                let temp = parent.join(format!(".pharos-enrollment-{}.tmp", hex::encode(random)));
                let save = (|| -> Result<(), String> {
                    let mut file = create_private(&temp).map_err(|_| "device save failed")?;
                    file.write_all(data.to_string().as_bytes()).and_then(|_| file.sync_all()).map_err(|_| "device save failed")?;
                    fs::rename(&temp, device).map_err(|_| "device save failed")?;
                    sync_directory(parent).map_err(|_| "device directory sync failed")?;
                    Ok(())
                })();
                if save.is_err() { let _ = fs::remove_file(&temp); return Err("device save failed; binding may exist, inspect and revoke it before retry".into()); }
                let _ = fs::remove_file(&receipt_path);
            }
            #[cfg(windows)]
            {
                // The verified directory handle anchors every publication operation.
                let temp_name = format!("{device_name}.enrollment-tmp");
                let mut file = parent_dir.create_file(&temp_name).map_err(|_| "device save failed; binding may exist")?;
                file.write_all(data.to_string().as_bytes()).and_then(|_| file.sync_all()).map_err(|_| "device save failed; binding may exist")?;
                // Windows cannot replace an open destination, even when it shares delete.
                // The reserved name remains present, fencing competing enrollments.
                drop(reserved.take());
                parent_dir.rename_replace(&file, device_name).map_err(|_| "device save failed; binding may exist")?;
                let _ = parent_dir.remove_file(&receipt_file);
            }
            Ok(json!({"nodeId":node,"localNodeId":local}))
        })();
        if result.is_err() && !uncertain {
            #[cfg(unix)]
            let _ = fs::remove_file(device);
            #[cfg(windows)]
            if let Some(reserved) = reserved.as_ref() { let _ = parent_dir.remove_file(reserved); }
        }
        return result.map_err(|e| {
            format!(
                "{e}; enrollment may be uncertain if the request was sent; inspect the .enrollment-pending receipt and revoke nodeId ed25519:{} before retry",
                hex::encode(signing.verifying_key().as_bytes())
            )
        });
    }
    if op == "revoke" && opts.contains_key("--node-id") {
        let node = get("--node-id")?;
        if !node.starts_with("ed25519:") || node.len() != 72 || hex::decode(&node[8..]).is_err() {
            return Err("invalid node ID".into());
        }
        let cookie = read_session(Path::new(get("--cookie-file")?), &base, &origin)?;
        request(
            &agent,
            "DELETE",
            endpoint(&base, &["api", "v1", "tenants", tenant, "nodes", node])?,
            &origin,
            Some(&cookie),
            None,
            None,
        )?;
        return Ok(json!({"revoked":true}));
    }
    let data: Value =
        serde_json::from_slice(&private_read(device, true)?).map_err(|_| "invalid device file")?;
    if data["base"] != base.as_str()
        || data["origin"] != origin.as_str()
        || data["tenant"] != tenant
    {
        return Err("device file belongs to another server, origin or tenant".into());
    }
    let node = data["nodeId"].as_str().ok_or("invalid device file")?;
    if op == "revoke" {
        let cookie = read_session(Path::new(get("--cookie-file")?), &base, &origin)?;
        request(
            &agent,
            "DELETE",
            endpoint(&base, &["api", "v1", "tenants", tenant, "nodes", node])?,
            &origin,
            Some(&cookie),
            None,
            None,
        )?;
        fs::remove_file(device).map_err(|_| "revoked but cannot remove device file")?;
        return Ok(json!({"revoked":true}));
    }
    let token = data["credential"]
        .as_str()
        .filter(|s| !s.contains(['\r', '\n']))
        .ok_or("invalid device file")?;
    let url = endpoint(&base, &["api", "v1", "tenants", tenant, "nodes", "me"])?;
    let response = agent
        .get(url.as_str())
        .set("Origin", &origin.origin().ascii_serialization())
        .set("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|_| "device status rejected")?;
    let value: Value = response.into_json().map_err(|_| "invalid device status")?;
    let observed = value["nodeId"].as_str().ok_or("invalid device status")?;
    if observed != node {
        return Err("device status identity mismatch".into());
    }
    if op == "reverify" {
        let node_dir = Path::new(get("--node-dir")?);
        let out_path = Path::new(get("--out")?);
        if !node_dir.is_absolute() || !out_path.is_absolute() || out_path == device {
            return Err("node directory and new output must be distinct absolute paths".into());
        }
        let identity: Value =
            serde_json::from_slice(&private_read(&node_dir.join("node-identity.json"), true)?)
                .map_err(|_| "invalid node identity")?;
        let local = identity["deviceId"]
            .as_str()
            .filter(|x| !x.is_empty())
            .ok_or("invalid node identity")?;
        let raw: [u8; 32] = private_read(&node_dir.join("signing.key"), true)?
            .try_into()
            .map_err(|_| "invalid signing key")?;
        let signing = ed25519_dalek::SigningKey::from_bytes(&raw);
        if identity["signingPublicKeyB64"]
            != base64::engine::general_purpose::STANDARD.encode(signing.verifying_key().as_bytes())
            || node
                != format!(
                    "ed25519:{}",
                    hex::encode(signing.verifying_key().as_bytes())
                )
            || value["localNodeId"] != local
            || value["status"] != "active"
        {
            return Err("local and server enrollment identity mismatch".into());
        }
        let current: Value = serde_json::from_slice(&private_read(device, true)?)
            .map_err(|_| "invalid device file")?;
        if current != data {
            return Err("device file changed during verification".into());
        }
        let rebuilt = json!({"bindingVersion":1,"base":base.as_str(),"origin":origin.as_str(),"tenant":tenant,"nodeId":node,"localNodeId":local,"credential":token});
        let mut out = create_private(out_path)
            .map_err(|_| "cannot create new private binding")?;
        out.write_all(rebuilt.to_string().as_bytes())
            .and_then(|_| out.sync_all())
            .map_err(|_| "cannot persist binding")?;
        let parent = out_path.parent().ok_or("invalid binding path")?;
        sync_directory(parent)
            .map_err(|_| "cannot sync binding directory")?;
        return Ok(json!({"nodeId":node,"localNodeId":local,"bindingFile":out_path}));
    }
    Ok(json!({"nodeId": observed, "active": true}))
}

pub(crate) fn default_node_policy_path() -> Result<std::path::PathBuf, String> {
    // A Node started by the installed helper keeps its policy beside its XDG
    // config, not in the user's global config directory. Prefer that path so
    // `pharos node policy` edits the file the running Node actually reads.
    let node_home = std::env::var_os("PHAROS_NODE_HOME").filter(|v| !v.is_empty());
    if node_home.is_some() {
        return default_node_policy_path_for(node_home.as_deref());
    }
    #[cfg(unix)]
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "HOME is not set".to_string())?;
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "HOME is not set".to_string())?;
    let home_path = std::path::PathBuf::from(home);
    if !home_path.is_absolute() {
        return Err("HOME must be absolute".into());
    }
    Ok(home_path.join(".config").join("pharos").join("node-policy.json"))
}

/// Pure resolver: an explicit Node home wins, otherwise the user config path.
pub(crate) fn default_node_policy_path_for(node_home: Option<&std::ffi::OsStr>) -> Result<std::path::PathBuf, String> {
    if let Some(home) = node_home {
        let home = std::path::PathBuf::from(home);
        if home.is_absolute() {
            return Ok(home.join("config").join("pharos").join("node-policy.json"));
        }
    }
    home_config_policy_path()
}

fn home_config_policy_path() -> Result<std::path::PathBuf, String> {
    #[cfg(unix)]
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "HOME is not set".to_string())?;
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "HOME is not set".to_string())?;
    let home_path = std::path::PathBuf::from(home);
    if !home_path.is_absolute() {
        return Err("HOME must be absolute".into());
    }
    Ok(home_path.join(".config").join("pharos").join("node-policy.json"))
}

pub(crate) fn load_or_default_policy(path: &Path) -> Result<crate::node_policy::CapabilityPolicy, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => crate::node_policy::CapabilityPolicy::load_from_file(path).map_err(|e| e.to_string()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            crate::node_policy::CapabilityPolicy::with_defaults(&[]).map_err(|e| e.to_string())
        }
        Err(err) => Err(err.to_string()),
    }
}

fn execute_node_policy(mut args: Vec<String>) -> Result<Value, String> {
    use crate::node_policy::Capability;
    if args.is_empty() {
        return Err(
            "node policy show|allow-root|revoke-root|enable|disable [CAP|--capability CAP] [--path ABS] [--policy-file ABS]"
                .into(),
        );
    }
    let sub = args.remove(0);
    let mut opts = HashMap::new();
    if matches!(sub.as_str(), "enable" | "disable")
        && args.first().is_some_and(|arg| !arg.starts_with("--"))
    {
        opts.insert("--capability".to_string(), args.remove(0));
    }
    let mut it = args.into_iter();
    while let Some(k) = it.next() {
        if !k.starts_with("--") || opts.contains_key(&k) {
            return Err("invalid or duplicate option".into());
        }
        let v = it.next().ok_or("missing option value")?;
        if v.starts_with("--") {
            return Err("missing option value".into());
        }
        opts.insert(k, v);
    }
    let allowed: &[&str] = match sub.as_str() {
        "show" => &["--policy-file"],
        "allow-root" | "revoke-root" => &["--path", "--policy-file"],
        "enable" | "disable" => &["--capability", "--policy-file"],
        _ => return Err("unknown node policy operation".into()),
    };
    if opts.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err("unknown option".into());
    }
    let get = |k: &str| -> Result<&str, String> {
        opts.get(k)
            .map(String::as_str)
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| format!("missing {k}"))
    };
    let policy_path = if let Some(raw) = opts.get("--policy-file") {
        let p = std::path::PathBuf::from(raw);
        if !p.is_absolute() {
            return Err("policy file must be absolute".into());
        }
        p
    } else {
        default_node_policy_path()?
    };
    let mut policy = load_or_default_policy(&policy_path)?;
    // A service-managed Node reads the policy beside its own home. Without that
    // home this command can silently edit a file the Node never loads, so say so.
    let node_home = std::env::var_os("PHAROS_NODE_HOME").filter(|v| !v.is_empty());
    let hint = (node_home.is_none() && opts.get("--policy-file").is_none()).then_some(
        "PHAROS_NODE_HOME is not set; if the Node runs as a service, pass --policy-file or set that home so this edits the file the Node reads",
    );
    match sub.as_str() {
        "show" => Ok(json!({
            "policyFile": policy_path,
            "nodeHome": node_home,
            "hint": hint,
            "roots": policy.roots(),
            "enabled": policy.enabled_names(),
        })),
        "allow-root" => {
            let root = Path::new(get("--path")?);
            if !root.is_absolute() {
                return Err("root path must be absolute".into());
            }
            policy.allow_root(root).map_err(|e| e.to_string())?;
            policy.save_to_file(&policy_path).map_err(|e| e.to_string())?;
            Ok(json!({
                "policyFile": policy_path,
                "roots": policy.roots(),
                "enabled": policy.enabled_names(),
            }))
        }
        "revoke-root" => {
            let root = Path::new(get("--path")?);
            if !root.is_absolute() {
                return Err("root path must be absolute".into());
            }
            let removed = policy.revoke_root(root).map_err(|e| e.to_string())?;
            policy.save_to_file(&policy_path).map_err(|e| e.to_string())?;
            Ok(json!({
                "policyFile": policy_path,
                "roots": policy.roots(),
                "enabled": policy.enabled_names(),
                "removed": removed,
            }))
        }
        "enable" | "disable" => {
            let cap_name = get("--capability")?;
            let cap = Capability::parse(cap_name)
                .ok_or_else(|| format!("unknown capability: {cap_name}"))?;
            if sub == "enable" {
                policy.enable(cap);
            } else {
                policy.disable(cap);
            }
            policy.save_to_file(&policy_path).map_err(|e| e.to_string())?;
            Ok(json!({
                "policyFile": policy_path,
                "roots": policy.roots(),
                "enabled": policy.enabled_names(),
            }))
        }
        _ => Err("unknown node policy operation".into()),
    }
}

pub(crate) fn private_read(path: &Path, strict: bool) -> Result<Vec<u8>, String> {
    #[cfg(unix)]
    let input = {
        let input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| "cannot open private file")?;
        let m = input
            .metadata()
            .map_err(|_| "cannot inspect private file")?;
        if !m.is_file()
            || m.uid() != unsafe { libc::geteuid() }
            || m.nlink() != 1
            || (strict && m.mode() & 0o077 != 0)
        {
            return Err("insecure private file".into());
        }
        input
    };
    #[cfg(windows)]
    let input = {
        let _ = strict;
        pharos_platform::open_private_file(path).map_err(|_| "cannot open private file")?
    };
    let mut data = Vec::new();
    input
        .take(16385)
        .read_to_end(&mut data)
        .map_err(|_| "cannot read private file")?;
    if data.len() > 16384 {
        return Err("private file too large".into());
    }
    Ok(data)
}

#[cfg(all(test, unix))]
mod recovery_tests {
    use super::*;
    use base64::Engine;
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn legacy_device_reverify_proves_server_key_and_distinct_local_identity() {
        let dir = tempfile::tempdir().unwrap();
        let node_dir = dir.path().join("node");
        fs::create_dir(&node_dir).unwrap();
        let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let node = format!("ed25519:{}", hex::encode(key.verifying_key().as_bytes()));
        let write = |path: &Path, bytes: &[u8]| {
            fs::write(path, bytes).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        };
        write(&node_dir.join("signing.key"), &[9; 32]);
        write(&node_dir.join("node-identity.json"),json!({"deviceId":"local-uuid","signingPublicKeyB64":base64::engine::general_purpose::STANDARD.encode(key.verifying_key().as_bytes())}).to_string().as_bytes());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let expected = node.clone();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut r = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let body =
                json!({"status":"active","nodeId":expected,"localNodeId":"local-uuid"}).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        });
        let old = dir.path().join("legacy-device");
        let out = dir.path().join("new-device");
        write(&old,json!({"base":base,"origin":base,"tenant":"tenant","nodeId":node,"credential":"synthetic"}).to_string().as_bytes());
        let args = vec![
            "reverify".into(),
            "--base-url".into(),
            base.clone(),
            "--origin".into(),
            base,
            "--tenant".into(),
            "tenant".into(),
            "--device-file".into(),
            old.display().to_string(),
            "--node-dir".into(),
            node_dir.display().to_string(),
            "--out".into(),
            out.display().to_string(),
        ];
        execute_node(args).unwrap();
        peer.join().unwrap();
        let saved: Value = serde_json::from_slice(&private_read(&out, true).unwrap()).unwrap();
        assert_eq!(saved["bindingVersion"], 1);
        assert_eq!(saved["localNodeId"], "local-uuid");
        assert_eq!(saved["nodeId"], node);
        assert_ne!(saved["nodeId"], saved["localNodeId"]);
        let untouched: Value = serde_json::from_slice(&private_read(&old, true).unwrap()).unwrap();
        assert!(untouched.get("bindingVersion").is_none());
    }

    #[test]
    fn cancelled_during_token_request_never_publishes_late_approval() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap()); let server_base=base.clone();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel(); let (go_tx, go_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            for i in 0..3 {
                let (mut stream,_) = listener.accept().unwrap(); stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut raw=Vec::new(); let mut b=[0u8;2048];
                loop { let n=stream.read(&mut b).unwrap(); if n==0 {break} raw.extend_from_slice(&b[..n]); if let Some(pos)=raw.windows(4).position(|w|w==b"\r\n\r\n") { let h=String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase(); let len=h.lines().find_map(|l|l.strip_prefix("content-length: ").and_then(|v|v.parse::<usize>().ok())).unwrap_or(0); if raw.len()>=pos+4+len {break} } }
                if i==1 {entered_tx.send(()).unwrap(); go_rx.recv().unwrap();}
                let body = if i==0 {json!({"device_code":"private", "user_code":"ABCD", "verification_uri":format!("{server_base}device"), "expires_in":60, "interval":1})} else if i==1 {json!({"access_token":"synthetic-user-token"})} else {json!({"ok":true})}.to_string();
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let tmp = tempfile::tempdir().unwrap(); let path=tmp.path().join("session"); let test_path=path.clone(); let parsed=Url::parse(&base).unwrap(); let flag=std::sync::Arc::new(std::sync::Mutex::new(false)); let f=flag.clone();
        let worker=std::thread::spawn(move || { let agent=ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(3)).build(); device_login_controlled(&agent,&parsed,&parsed,&test_path,|_,_| {},&f) });
        entered_rx.recv_timeout(Duration::from_secs(4)).unwrap(); *flag.lock().unwrap()=true; go_tx.send(()).unwrap();
        assert!(worker.join().unwrap().unwrap_err().contains("cancelled")); server.join().unwrap(); assert!(!path.exists()); assert_eq!(fs::read_dir(tmp.path()).unwrap().count(),0);
    }

    #[test]
    fn cancelled_device_notice_never_publishes_session() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let server_base = base.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut raw = Vec::new(); let mut b = [0u8; 2048];
            loop { let n = stream.read(&mut b).unwrap(); if n == 0 { break; } raw.extend_from_slice(&b[..n]); if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") { let h = String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase(); let len = h.lines().find_map(|l| l.strip_prefix("content-length: ").and_then(|v| v.parse::<usize>().ok())).unwrap_or(0); if raw.len() >= pos + 4 + len { break; } } }
            let body = json!({"device_code":"private", "user_code":"ABCD", "verification_uri":format!("{server_base}device"), "expires_in":60, "interval":1}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let tmp = tempfile::tempdir().unwrap(); let path = tmp.path().join("session");
        let parsed = Url::parse(&base).unwrap(); let flag = std::sync::Mutex::new(false);
        let agent = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(3)).build();
        let result = device_login_controlled(&agent, &parsed, &parsed, &path, |_, _| { *flag.lock().unwrap() = true; }, &flag);
        server.join().unwrap();
        assert!(result.unwrap_err().contains("cancelled"));
        assert!(!path.exists());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn device_authorization_mock_accepts_and_denies_without_writing_secret_on_denial() {
        use std::os::unix::fs::PermissionsExt;
        for approved in [true, false] {
            let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base=format!("http://{}/",listener.local_addr().unwrap());
            let server_base=base.clone();
            let server=std::thread::spawn(move || {
                for index in 0..2 {
                    let (mut stream,_)=listener.accept().unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    let mut raw=Vec::new(); let mut b=[0u8;2048];
                    loop { let n=stream.read(&mut b).unwrap(); if n==0 {break} raw.extend_from_slice(&b[..n]); if let Some(pos)=raw.windows(4).position(|w|w==b"\r\n\r\n") { let h=String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase(); let len=h.lines().find_map(|l|l.strip_prefix("content-length: ").and_then(|v|v.parse::<usize>().ok())).unwrap_or(0); if raw.len()>=pos+4+len {break} } }
                    let (status,body)=if index==0 {("200 OK",json!({"device_code":"private-code","user_code":"ABCD-EFGH","verification_uri":format!("{server_base}device"),"expires_in":60,"interval":1}))} else if approved {("200 OK",json!({"access_token":"synthetic-user-token"}))} else {("400 Bad Request",json!({"error":"access_denied"}))};
                    let body=body.to_string(); write!(stream,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
                }
            });
            let tmp=tempfile::tempdir().unwrap();let path=tmp.path().join("session");let parsed=Url::parse(&base).unwrap();
            let agent=ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(3)).build();
            let result=device_login(&agent,&parsed,&parsed,&path);
            server.join().unwrap();
            if approved {assert!(result.is_ok()); assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777,0o600); assert_eq!(read_session(&path,&parsed,&parsed).unwrap(),"Bearer synthetic-user-token");}
            else {assert!(result.unwrap_err().contains("denied")); assert!(!path.exists());}
        }
    }

    #[test]
    fn successful_enrollment_atomically_publishes_private_node_credential() {
        let key = ed25519_dalek::SigningKey::from_bytes(&[9;32]);
        let public=base64::engine::general_purpose::STANDARD.encode(key.verifying_key().as_bytes());
        let node_id=format!("ed25519:{}",hex::encode(key.verifying_key().as_bytes()));
        let server_node=node_id.clone();
        let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base=format!("http://{}/",listener.local_addr().unwrap());
        let server=std::thread::spawn(move || {
            for index in 0..3 {
                let (mut stream,_)=listener.accept().unwrap(); stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut raw=Vec::new();let mut b=[0u8;2048];loop {let n=stream.read(&mut b).unwrap();if n==0{break}raw.extend_from_slice(&b[..n]);if let Some(pos)=raw.windows(4).position(|w|w==b"\r\n\r\n"){let h=String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase();let len=h.lines().find_map(|l|l.strip_prefix("content-length: ").and_then(|v|v.parse::<usize>().ok())).unwrap_or(0);if raw.len()>=pos+4+len{break}}}
                let body=match index {0=>json!({"id":"synthetic-user"}),1=>json!({"challengeId":"challenge","nonce":"nonce","expiresAt":4102444800_i64}),_=>json!({"nodeId":server_node,"credential":"phn1_synthetic"})}.to_string();
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let tmp=tempfile::tempdir().unwrap();let node=tmp.path().join("node");fs::create_dir(&node).unwrap();
        fs::write(node.join("node-identity.json"),json!({"deviceId":"local-id","signingPublicKeyB64":public}).to_string()).unwrap();
        fs::write(node.join("signing.key"),key.to_bytes()).unwrap();fs::set_permissions(node.join("signing.key"),fs::Permissions::from_mode(0o600)).unwrap();
        let cookie=tmp.path().join("cookie");fs::write(&cookie,json!({"base":base,"origin":base,"cookie":"session=synthetic"}).to_string()).unwrap();fs::set_permissions(&cookie,fs::Permissions::from_mode(0o600)).unwrap();
        let device=tmp.path().join("device.json");
        let args=vec!["enroll".into(),"--base-url".into(),base.clone(),"--origin".into(),base,"--cookie-file".into(),cookie.to_str().unwrap().into(),"--tenant".into(),"tenant-a".into(),"--node-dir".into(),node.to_str().unwrap().into(),"--device-file".into(),device.to_str().unwrap().into()];
        let result=execute_node(args).unwrap();server.join().unwrap();
        assert_eq!(result["nodeId"],node_id); let stored:Value=serde_json::from_slice(&private_read(&device,true).unwrap()).unwrap();assert_eq!(stored["credential"],"phn1_synthetic");
        assert_eq!(fs::metadata(&device).unwrap().permissions().mode() & 0o777,0o600);
        assert!(!tmp.path().join("device.json.enrollment-pending").exists());
        assert!(!fs::read_dir(tmp.path()).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".pharos-enrollment-")));
    }

    #[test]
    fn lost_enrollment_reply_keeps_private_receipt_and_blocks_retry() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            let mut index = 0usize;
            while std::time::Instant::now() < until && index < 3 {
                let (mut stream, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(_) => break,
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                // Drop the third reply to simulate a lost enrollment response.
                if index == 2 {
                    index += 1;
                    break;
                }
                let payload = if index == 0 {
                    r#"{"id":"synthetic-user"}"#
                } else {
                    r#"{"challengeId":"challenge","nonce":"nonce","expiresAt":4102444800}"#
                };
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",payload.len(),payload).unwrap();
                index += 1;
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let node = dir.path().join("node");
        std::fs::create_dir(&node).unwrap();
        let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let public =
            base64::engine::general_purpose::STANDARD.encode(key.verifying_key().as_bytes());
        std::fs::write(
            node.join("node-identity.json"),
            json!({"deviceId":"local-id","signingPublicKeyB64":public}).to_string(),
        )
        .unwrap();
        std::fs::write(node.join("signing.key"), key.to_bytes()).unwrap();
        std::fs::set_permissions(
            node.join("signing.key"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        let base = format!("http://{address}/");
        let cookie = dir.path().join("cookie");
        std::fs::write(
            &cookie,
            json!({"base":base,"origin":base,"cookie":"session=synthetic"}).to_string(),
        )
        .unwrap();
        std::fs::set_permissions(&cookie, std::fs::Permissions::from_mode(0o600)).unwrap();
        let device = dir.path().join("device.json");
        let args = vec![
            "enroll".into(),
            "--base-url".into(),
            base.clone(),
            "--origin".into(),
            base.clone(),
            "--cookie-file".into(),
            cookie.to_str().unwrap().into(),
            "--tenant".into(),
            "tenant-a".into(),
            "--node-dir".into(),
            node.to_str().unwrap().into(),
            "--device-file".into(),
            device.to_str().unwrap().into(),
        ];
        let error = execute_node(args.clone()).unwrap_err();
        server.join().unwrap();
        assert!(error.contains("enrollment may be uncertain"));
        let mut pending = device.as_os_str().to_os_string();
        pending.push(".enrollment-pending");
        let pending = std::path::PathBuf::from(pending);
        let receipt: Value = serde_json::from_slice(&std::fs::read(&pending).unwrap()).unwrap();
        assert_eq!(receipt["state"], "enrollment_uncertain");
        assert_eq!(receipt["tenant"], "tenant-a");
        assert_eq!(
            std::fs::metadata(&pending).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(
            !std::fs::read_to_string(&pending)
                .unwrap()
                .contains("credential")
        );
        assert!(
            execute_node(args)
                .unwrap_err()
                .contains("cannot reserve private device file")
        );
    }

    #[test]
    fn node_policy_subcommands_round_trip_0600_and_keep_shell_exec_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let repo = base.join("repo");
        fs::create_dir(&repo).unwrap();
        let policy_file = base.join("config/node-policy.json");
        let pf = policy_file.display().to_string();
        let repo_str = repo.display().to_string();
        let args = |items: &[&str]| items.iter().map(|s| (*s).to_string()).collect();

        // `show` before creation returns empty roots and defaults without shell.exec.
        let initial = execute_node(args(&["policy", "show", "--policy-file", &pf])).unwrap();
        assert_eq!(initial["roots"], json!([]));
        assert_eq!(
            initial["enabled"],
            json!(["fs.browse", "project.create", "session.create", "session.chat"])
        );
        assert!(!policy_file.exists());

        // `allow-root` writes 0600 policy file and deduplicates roots.
        let allowed = execute_node(args(&[
            "policy",
            "allow-root",
            "--path",
            &repo_str,
            "--policy-file",
            &pf,
        ]))
        .unwrap();
        assert_eq!(allowed["roots"], json!([repo_str]));
        assert_eq!(
            fs::metadata(&policy_file).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let desktop = execute_node(args(&[
            "policy",
            "enable",
            "desktop.control",
            "--policy-file",
            &pf,
        ]))
        .unwrap();
        assert!(
            desktop["enabled"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "desktop.control")
        );
        assert!(
            execute_node(args(&[
                "policy",
                "enable",
                "desktop.control",
                "--capability",
                "shell.exec",
                "--policy-file",
                &pf
            ]))
            .is_err()
        );

        // `enable` / `disable` toggle `shell.exec` explicitly.
        let enabled = execute_node(args(&[
            "policy",
            "enable",
            "--capability",
            "shell.exec",
            "--policy-file",
            &pf,
        ]))
        .unwrap();
        assert!(enabled["enabled"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "shell.exec"));

        let disabled = execute_node(args(&[
            "policy",
            "disable",
            "--capability",
            "shell.exec",
            "--policy-file",
            &pf,
        ]))
        .unwrap();
        assert!(!disabled["enabled"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "shell.exec"));

        // `revoke-root` removes the root and reports removed boolean.
        let revoked = execute_node(args(&[
            "policy",
            "revoke-root",
            "--path",
            &repo_str,
            "--policy-file",
            &pf,
        ]))
        .unwrap();
        assert_eq!(revoked["removed"], json!(true));
        assert_eq!(revoked["roots"], json!([]));

        let revoked_again = execute_node(args(&[
            "policy",
            "revoke-root",
            "--path",
            &repo_str,
            "--policy-file",
            &pf,
        ]))
        .unwrap();
        assert_eq!(revoked_again["removed"], json!(false));

        // Relative paths fail closed.
        assert!(execute_node(args(&[
            "policy",
            "allow-root",
            "--path",
            "relative/repo",
            "--policy-file",
            &pf,
        ]))
        .is_err());
        assert!(execute_node(args(&[
            "policy",
            "show",
            "--policy-file",
            "relative.json",
        ]))
        .is_err());
    }
}

#[cfg(all(test, windows))]
mod windows_private_tests {
    use super::*;

    #[test]
    fn device_login_publishes_and_preserves_existing_session() {
        for existing in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let base = format!("http://{}/", listener.local_addr().unwrap());
            let server_base = base.clone();
            let server = std::thread::spawn(move || {
                let mut requests = Vec::new();
                for index in 0..if existing { 3 } else { 2 } {
                    let deadline = std::time::Instant::now() + Duration::from_secs(8);
                    let mut stream = loop {
                        match listener.accept() {
                            Ok((stream, _)) => break stream,
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                            Err(e) => panic!("mock server accept failed: {e}"),
                        }
                    };
                    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    let mut raw = Vec::new();
                    let mut buffer = [0u8; 2048];
                    loop {
                        let n = stream.read(&mut buffer).unwrap();
                        if n == 0 { break; }
                        raw.extend_from_slice(&buffer[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let headers = String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase();
                            let len = headers.lines().find_map(|line| line.strip_prefix("content-length: ").and_then(|v| v.parse::<usize>().ok())).unwrap_or(0);
                            if raw.len() >= pos + 4 + len { break; }
                        }
                    }
                    requests.push(String::from_utf8(raw).unwrap());
                    let body = match index {
                        0 => json!({"device_code":"private-code", "user_code":"ABCD-EFGH", "verification_uri":format!("{server_base}device"), "expires_in":60, "interval":1}),
                        1 => json!({"access_token":"new-synthetic-token"}),
                        _ => json!({"ok":true}),
                    }.to_string();
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
                }
                requests
            });
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("private");
            pharos_platform::create_private_dir(&root).unwrap();
            let path = root.join("session");
            let parsed = Url::parse(&base).unwrap();
            if existing {
                let mut old = create_private(&path).unwrap();
                write!(old, "{}", json!({"version":1,"authKind":"userBearer","base":base,"origin":base,"accessToken":"old-synthetic-token"})).unwrap();
            }
            let agent = ureq::AgentBuilder::new().redirects(0).timeout(Duration::from_secs(3)).build();
            let result = device_login_controlled(&agent, &parsed, &parsed, &path, |_, _| {}, &std::sync::Mutex::new(false));
            let requests = server.join().unwrap();
            assert!(requests[0].starts_with("POST /auth/device/code "));
            assert!(requests[1].starts_with("POST /auth/device/token "));
            if existing {
                assert!(result.unwrap_err().contains("cannot publish user session"));
                assert!(requests[2].starts_with("POST /auth/sign-out "));
                assert!(requests[2].to_ascii_lowercase().contains("authorization: bearer new-synthetic-token"));
                assert_eq!(read_session(&path, &parsed, &parsed).unwrap(), "Bearer old-synthetic-token");
            } else {
                assert!(result.is_ok(), "{result:?}");
                assert_eq!(read_session(&path, &parsed, &parsed).unwrap(), "Bearer new-synthetic-token");
            }
            let names: Vec<_> = fs::read_dir(&root).unwrap().map(|entry| entry.unwrap().file_name()).collect();
            assert_eq!(names, [std::ffi::OsString::from("session")]);
        }
    }
    #[test]
    fn enrollment_publication_is_anchored_and_atomic() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("private");
        pharos_platform::create_private_dir(&root).unwrap();
        let dir = pharos_platform::PrivateDirectory::open(&root).unwrap();
        let reserved = dir.create_file("device").unwrap();
        let mut receipt = dir.create_file("device.enrollment-pending").unwrap();
        receipt.write_all(b"pending").unwrap();
        receipt.sync_all().unwrap();
        let mut temp = dir.create_file("device.enrollment-tmp").unwrap();
        temp.write_all(b"credential").unwrap();
        temp.sync_all().unwrap();
        // The destination stays reserved by name until publication, but Windows
        // requires its handle closed before an atomic replacement.
        drop(reserved);
        dir.rename_replace(&temp, "device").unwrap();
        dir.remove_file(&receipt).unwrap();
        drop(receipt);
        drop(temp);
        assert_eq!(private_read(&root.join("device"), true).unwrap(), b"credential");
        assert!(!root.join("device.enrollment-pending").exists());
    }
    #[test]
    fn sessions_are_private_and_reject_hard_links() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("private");
        pharos_platform::create_private_dir(&root).unwrap();
        let path = root.join("session");
        let base = validated_url("http://127.0.0.1:1111", false).unwrap();
        let mut file = create_private(&path).unwrap();
        write!(file, "{{\"base\":\"{}\",\"origin\":\"{}\",\"cookie\":\"synthetic\"}}", base, base).unwrap();
        drop(file);
        assert!(read_session(&path, &base, &base).is_ok());
        let link = root.join("hardlink");
        fs::hard_link(&path, &link).unwrap();
        assert!(read_session(&path, &base, &base).is_err());
    }
}
