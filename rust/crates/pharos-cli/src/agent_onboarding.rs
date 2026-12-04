//! Read-only observations of user-level provider integration; never print config content.
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_CONFIG: u64 = 1024 * 1024;

fn file_state(path: &Path) -> &'static str {
    match fs::metadata(path) {
        Ok(m) if m.is_file() => "present",
        Ok(_) => "unknown",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing",
        Err(_) => "unknown",
    }
}

fn hook_observation(path: &Path) -> &'static str {
    match fs::metadata(path) {
        Ok(m) if m.is_file() && m.len() <= MAX_CONFIG => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return "missing",
        _ => return "unknown",
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = match options.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return "missing",
        Err(_) => return "unknown",
    };
    if !file
        .metadata()
        .map(|m| m.is_file() && m.len() <= MAX_CONFIG)
        .unwrap_or(false)
    {
        return "unknown";
    }
    let mut contents = Vec::new();
    if file
        .by_ref()
        .take(MAX_CONFIG + 1)
        .read_to_end(&mut contents)
        .is_err()
        || contents.len() as u64 > MAX_CONFIG
    {
        return "unknown";
    }
    let Ok(value) = serde_json::from_slice::<Value>(&contents) else {
        return "unknown";
    };
    fn contains_command(v: &Value) -> bool {
        match v {
            Value::Object(map) => map.iter().any(|(key, value)| {
                (key == "command"
                    && value.as_str().is_some_and(|s| {
                        let words: Vec<_> = s.split_whitespace().collect();
                        words.windows(5).any(|w| {
                            Path::new(w[0]).file_name().is_some_and(|x| x == "pharos")
                                && w[1..] == ["hook", "--", "session", "status"]
                        })
                    }))
                    || contains_command(value)
            }),
            Value::Array(values) => values.iter().any(contains_command),
            _ => false,
        }
    }
    match value.get("hooks") {
        Some(hooks) if hooks.is_object() => {
            if contains_command(hooks) {
                "present"
            } else {
                "missing"
            }
        }
        None if value.is_object() => "missing",
        _ => "unknown",
    }
}

fn executable(name: &str) -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    for dir in env::split_paths(&paths) {
        for candidate in executable_names(name) {
            let path = dir.join(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}
fn executable_names(name: &str) -> Vec<String> {
    if cfg!(windows) {
        vec![
            format!("{name}.exe"),
            format!("{name}.cmd"),
            format!("{name}.bat"),
        ]
    } else {
        vec![name.to_owned()]
    }
}
#[cfg(unix)]
fn version(path: &Path) -> Option<String> {
    use std::os::fd::AsRawFd;
    let mut child = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let fd = stdout.as_raw_fd();
    // The fd belongs to stdout and remains open throughout this block.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut bytes = Vec::new();
    let mut exited = None;
    let mut eof = false;
    loop {
        let mut buf = [0u8; 1024];
        match stdout.read(&mut buf) {
            Ok(0) => eof = true,
            Ok(n) => {
                bytes.extend_from_slice(&buf[..n]);
                if bytes.len() > 4096 {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => break,
        }
        if exited.is_none() {
            match child.try_wait() {
                Ok(status) => exited = status,
                Err(_) => break,
            }
        }
        if eof && exited.is_some() {
            if !exited?.success() {
                return None;
            }
            let text = std::str::from_utf8(&bytes).ok()?;
            return text
                .split_whitespace()
                .find(|word| {
                    word.len() <= 32
                        && word.contains('.')
                        && word.bytes().all(|c| c.is_ascii_digit() || c == b'.')
                })
                .map(str::to_owned);
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if exited.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    None
}

// Native Windows pipe reads need a separately bounded implementation; do not spawn
// an unbounded reader or pretend that an unobserved version is known.
#[cfg(not(unix))]
fn version(_path: &Path) -> Option<String> {
    None
}

fn provider(name: &str, home: &Path, config: PathBuf, skills: Vec<(&str, PathBuf)>) -> Value {
    let exe = executable(name);
    let ver = exe.as_deref().and_then(version);
    json!({"provider": name, "executable": {"state": if exe.is_some() {"present"} else {"unknown"}, "path": exe, "version": ver},
        "user_config": {"path": config, "state": file_state(&config), "pharos_status_hook": hook_observation(&config)},
        "user_skill_locations": skills.iter().map(|(scope, path)| json!({"scope":scope, "path":path, "state":file_state(path)})).collect::<Vec<_>>(),
        "other_sources": "unknown", "hook_trust": "unknown", "home": home})
}

pub(crate) fn inspect() -> Value {
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let Some(home) = home else {
        return json!({"status":"unknown", "reason":"home_unavailable"});
    };
    let claude = env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"));
    let codex = env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    json!({"status":"observed", "read_only":true, "scope":"user_paths_only", "providers":[
        provider("claude", &home, claude.join("settings.json"), vec![("current_user", claude.join("skills/pharos/SKILL.md"))]),
        provider("codex", &home, codex.join("hooks.json"), vec![("current_user", home.join(".agents/skills/pharos/SKILL.md")), ("legacy_user", codex.join("skills/pharos/SKILL.md"))])]})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_observation_never_serializes_config_contents() {
        let d = tempfile::tempdir().unwrap();
        let config = d.path().join("settings.json");
        fs::write(&config, r#"{"hooks":{},"token":"sensitive-test-token"}"#).unwrap();
        let observation = provider(
            "unlikely-provider-absent",
            d.path(),
            config,
            vec![("current_user", d.path().join("SKILL.md"))],
        );
        assert_eq!(observation["user_config"]["pharos_status_hook"], "missing");
        assert!(!observation.to_string().contains("sensitive-test-token"));
        assert_eq!(observation["hook_trust"], "unknown");
    }

    #[cfg(unix)]
    #[test]
    fn version_probe_is_bounded_even_when_process_stalls() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("probe");
        fs::write(&p, "#!/bin/sh\nexec sleep 8\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        let started = Instant::now();
        assert_eq!(version(&p), None);
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[cfg(unix)]
    #[test]
    fn fifo_is_rejected_without_waiting_for_a_writer_and_symlinked_file_works() {
        use std::{
            ffi::CString,
            os::unix::{ffi::OsStrExt, fs::symlink},
            sync::mpsc,
        };
        let d = tempfile::tempdir().unwrap();
        let fifo = d.path().join("fifo");
        let path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let (sender, receiver) = mpsc::channel();
        let check = fifo.clone();
        let thread = std::thread::spawn(move || {
            let _ = sender.send(hook_observation(&check));
        });
        let observed = receiver.recv_timeout(Duration::from_secs(1));
        if observed.is_err() {
            let _ = fs::OpenOptions::new().write(true).open(&fifo);
        }
        thread.join().unwrap();
        assert_eq!(observed.unwrap(), "unknown");
        let config = d.path().join("config");
        fs::write(&config, r#"{"hooks":{}}"#).unwrap();
        let link = d.path().join("link");
        symlink(&config, &link).unwrap();
        assert_eq!(hook_observation(&link), "missing");
    }

    #[cfg(unix)]
    #[test]
    fn inherited_stdout_does_not_leave_reader_waiting_on_grandchild() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("probe");
        fs::write(&p, "#!/bin/sh\nsleep 3 &\necho 1.2.3\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        let started = Instant::now();
        assert_eq!(version(&p), None);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn skill_locations_are_separate_and_only_file_presence_is_claimed() {
        let d = tempfile::tempdir().unwrap();
        let current = d.path().join(".agents/skills/pharos/SKILL.md");
        let legacy = d.path().join(".codex/skills/pharos/SKILL.md");
        fs::create_dir_all(current.parent().unwrap()).unwrap();
        fs::write(&current, "test").unwrap();
        let observation = provider(
            "unlikely-provider-absent",
            d.path(),
            d.path().join("config"),
            vec![("current_user", current), ("legacy_user", legacy)],
        );
        assert_eq!(observation["user_skill_locations"][0]["state"], "present");
        assert_eq!(observation["user_skill_locations"][1]["state"], "missing");
        assert_eq!(observation["other_sources"], "unknown");
    }

    #[test]
    fn hook_state_is_limited_to_command_and_never_treats_invalid_json_as_missing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        assert_eq!(hook_observation(&p), "missing");
        fs::write(&p, r#"{"hooks":{"Stop":[{"hooks":[{"command":"pharos hook -- session status --owner-token-file /secret"}]}]},"token":"private"}"#).unwrap();
        assert_eq!(hook_observation(&p), "present");
        fs::write(&p, r#"{"token":"pharos hook -- session status"}"#).unwrap();
        assert_eq!(hook_observation(&p), "missing");
        fs::write(&p, "{").unwrap();
        assert_eq!(hook_observation(&p), "unknown");
    }
}

pub(crate) fn execute(args: &[String]) -> Result<Value, String> {
    if args.is_empty() || args.len() > 2 || (args.len() == 2 && args[1] != "--json") {
        return Err("usage: pharos node agent check|preview [--json]".into());
    }
    match args[0].as_str() {
        "check" => Ok(inspect()),
        "preview" => Ok(
            json!({"read_only":true, "changes_applied":false, "observations":inspect(),
            "proposed": [
                {"provider":"claude", "action":"review merging Pharos status hooks into user settings", "automatic_apply_available":false},
                {"provider":"codex", "action":"review merging Pharos status hooks into user hooks; review and trust in /hooks", "automatic_apply_available":false},
                {"provider":"both", "action":"Pharos skill distribution is not yet available", "automatic_apply_available":false}
            ]}),
        ),
        _ => Err("usage: pharos node agent check|preview [--json]".into()),
    }
}
