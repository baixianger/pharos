//! Live / scripted CLI checks for ephemeral adapters (ADR-0019).
//!
//! Live vendor turns are ignored by default (`PHAROS_EPHEMERAL_LIVE=1` to enable).
//! Claude live OAuth may be expired — fixture coverage lives in the lib unit tests.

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
#[ignore = "Claude OAuth may be expired; use stream-json fixture unit test instead"]
fn live_claude_print_ephemeral_pending_oauth() {
    if env::var("PHAROS_EPHEMERAL_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    let mut vendor = ClaudeEphemeral::from_path().expect("claude on PATH");
    let workspace = temp_workspace();
    let mut ownership = ProcessOwnership::default();
    let result = run_ephemeral(&mut vendor, &mut ownership, &request(workspace.clone()));
    // Mark pending when auth fails rather than silently green.
    if result.raw_stderr.to_lowercase().contains("authenticat")
        || result.raw_stdout.to_lowercase().contains("authenticat")
    {
        eprintln!("NEEDS OWNER / live Claude: OAuth expired — fixture path remains green");
    }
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
