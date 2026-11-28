//! Live / scripted CLI checks for ephemeral adapters (ADR-0019).
//!
//! Live vendor turns: `PHAROS_EPHEMERAL_LIVE=1 cargo test -p pharos-agent-session --test ephemeral_cli_adapters -- --ignored`.
//! Claude: use **real HOME** (macOS Keychain OAuth). Isolate only via temp project dir + `.claude/settings.json` (`--settings`). Never print credentials.

use pharos_agent_session::{
    ClaudeEphemeral, CodexEphemeral, CursorEphemeral, EphemeralBrief, EphemeralRunRequest,
    EphemeralStatus, EphemeralVendor, OpenCodeEphemeral, ProcessOwnership, resolve_on_path,
    run_ephemeral,
};
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;
use std::{env, fs};

fn temp_workspace() -> PathBuf {
    let dir = env::temp_dir().join(format!("pharos-ephemeral-{}", uuid_like()));
    fs::create_dir_all(&dir).expect("workspace");
    dir
}

fn uuid_like() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    )
}

fn brief() -> EphemeralBrief {
    EphemeralBrief {
        goal: "Reply with the required JSON report only.".into(),
        done_criteria: "Valid structured report.".into(),
        context: "ephemeral adapter test".into(),
        boundaries: "Do not modify files.".into(),
        human_decision: None,
    }
}

fn request(workspace: PathBuf) -> EphemeralRunRequest {
    EphemeralRunRequest {
        workspace,
        brief: brief(),
        model: None,
        timeout: Duration::from_secs(120),
    }
}

/// Scripted "vendor" that prints a valid report — proves spawn/teardown ownership path.
#[test]
fn scripted_cli_adapter_delivers_and_tears_down() {
    let workspace = temp_workspace();
    let script = workspace.join("fake-vendor.sh");
    let mut file = fs::File::create(&script).expect("script");
    writeln!(
        file,
        "#!/bin/sh\nprintf '%s\\n' '```json'\nprintf '%s\\n' '{{\"conclusion\":\"scripted\",\"changes\":[],\"artifacts\":[],\"open_issues\":[]}}'\nprintf '%s\\n' '```'"
    )
    .unwrap();
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();
    }

    struct ScriptVendor(PathBuf);
    impl EphemeralVendor for ScriptVendor {
        fn capabilities(&self) -> pharos_agent_session::VendorCapabilities {
            pharos_agent_session::VendorCapabilities {
                id: "script",
                supports_native_resume: false,
                supports_multi_thread_session: false,
                headless_oneshot: true,
            }
        }
        fn run_once(
            &mut self,
            _prompt: &str,
            request: &EphemeralRunRequest,
        ) -> Result<pharos_agent_session::VendorRunOutput, pharos_agent_session::AdapterError>
        {
            let output = Command::new(&self.0)
                .current_dir(&request.workspace)
                .output()
                .map_err(|e| pharos_agent_session::AdapterError::new(e.to_string()))?;
            Ok(pharos_agent_session::VendorRunOutput {
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                exit_code: output.status.code(),
                recent_tools: Vec::new(),
                context_percent: None,
            })
        }
        fn teardown(&mut self) -> Result<(), pharos_agent_session::AdapterError> {
            Ok(())
        }
    }

    let mut vendor = ScriptVendor(script);
    let mut ownership = ProcessOwnership::default();
    let result = run_ephemeral(&mut vendor, &mut ownership, &request(workspace.clone()));
    assert_eq!(result.status, EphemeralStatus::Delivered);
    assert_eq!(
        result.report.as_ref().map(|r| r.conclusion.as_str()),
        Some("scripted")
    );
    assert!(ownership.is_torn_down());
    let _ = fs::remove_dir_all(workspace);
}

#[test]
#[ignore = "set PHAROS_EPHEMERAL_LIVE=1; hits real Codex"]
fn live_codex_exec_ephemeral() {
    if env::var("PHAROS_EPHEMERAL_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    let mut vendor = CodexEphemeral::from_path().expect("codex on PATH");
    let workspace = temp_workspace();
    let mut ownership = ProcessOwnership::default();
    let mut req = request(workspace.clone());
    req.timeout = Duration::from_secs(180);
    let result = run_ephemeral(&mut vendor, &mut ownership, &req);
    assert!(
        matches!(
            result.status,
            EphemeralStatus::Delivered | EphemeralStatus::Undelivered | EphemeralStatus::Failed
        ),
        "{result:?}"
    );
    assert!(ownership.is_torn_down());
    let _ = fs::remove_dir_all(workspace);
}

#[test]
#[ignore = "set PHAROS_EPHEMERAL_LIVE=1; hits real Claude with login Keychain (real HOME)"]
fn live_claude_print_ephemeral() {
    if env::var("PHAROS_EPHEMERAL_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    // Real HOME required: Claude OAuth is in the macOS login Keychain, not ~/.claude.json.
    assert!(
        env::var_os("HOME").is_some(),
        "HOME must be set to the login home for Keychain OAuth"
    );
    let workspace = temp_workspace();
    let settings_dir = workspace.join(".claude");
    fs::create_dir_all(&settings_dir).expect("settings dir");
    // Project-local settings only (hooks isolation). Do not rewrite HOME or copy credentials.
    fs::write(
        settings_dir.join("settings.json"),
        r#"{"hooks":{}}"#,
    )
    .expect("settings");
    let mut vendor = ClaudeEphemeral::from_path().expect("claude on PATH");
    let mut ownership = ProcessOwnership::default();
    let mut req = request(workspace.clone());
    req.timeout = Duration::from_secs(180);
    req.brief.goal = "Return only the required Pharos structured JSON report. conclusion must be exactly: claude-live-ok".into();
    req.brief.done_criteria = "Valid structured report with conclusion claude-live-ok.".into();
    let result = run_ephemeral(&mut vendor, &mut ownership, &req);
    // Do not print stdout/stderr (may include paths or session metadata).
    assert_eq!(
        result.status,
        EphemeralStatus::Delivered,
        "status={:?} attempts={} escalate={} stderr_bytes={}",
        result.status,
        result.attempts,
        result.escalate_to_super_agent,
        result.raw_stderr.len()
    );
    assert_eq!(
        result.report.as_ref().map(|r| r.conclusion.as_str()),
        Some("claude-live-ok")
    );
    assert!(ownership.is_torn_down());
    let _ = fs::remove_dir_all(workspace);
}

#[test]
#[ignore = "set PHAROS_EPHEMERAL_LIVE=1; hits real Cursor agent"]
fn live_cursor_agent_print_ephemeral() {
    if env::var("PHAROS_EPHEMERAL_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    let mut vendor = CursorEphemeral::from_path().expect("agent on PATH");
    let workspace = temp_workspace();
    let mut ownership = ProcessOwnership::default();
    let result = run_ephemeral(&mut vendor, &mut ownership, &request(workspace.clone()));
    assert!(ownership.is_torn_down());
    assert!(matches!(
        result.status,
        EphemeralStatus::Delivered | EphemeralStatus::Undelivered | EphemeralStatus::Failed
    ));
    let _ = fs::remove_dir_all(workspace);
}

#[test]
fn opencode_missing_binary_is_explicit() {
    if resolve_on_path("opencode").is_some() {
        let vendor = OpenCodeEphemeral::from_path();
        assert!(vendor.is_ok());
    } else {
        match OpenCodeEphemeral::from_path() {
            Ok(_) => panic!("expected missing opencode"),
            Err(err) => assert!(err.message.contains("opencode")),
        }
    }
}
