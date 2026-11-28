//! Server↔Node ephemeral loopback: dispatch → claim → fake/CLI runner → Thread messages.

use pharos_agent_session::{
    DispatchEphemeralRequest, EphemeralBriefWire, EphemeralObjective, EphemeralStatus,
    MemoryEphemeralHub, execute_claimed_on_hub, resolve_on_path,
};
use std::path::PathBuf;
use std::time::Duration;
use std::{env, fs};

fn temp_workspace() -> PathBuf {
    let dir = env::temp_dir().join(format!(
        "pharos-eph-srv-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn objective(vendor: &str, workspace: &PathBuf) -> EphemeralObjective {
    EphemeralObjective {
        pharos: "ephemeral.run".into(),
        version: 1,
        vendor: vendor.into(),
        workspace: workspace.display().to_string(),
        brief: EphemeralBriefWire {
            goal: "Return the required JSON report.".into(),
            done_criteria: "Valid structured report.".into(),
            context: "phase-2 loopback".into(),
            boundaries: "Do not modify files.".into(),
            human_decision: None,
        },
        model: None,
        timeout_seconds: Some(120),
        member_agent_id: Some("member-agent-1".into()),
    }
}

#[test]
fn fake_runner_posts_progress_and_final_into_thread() {
    let hub = MemoryEphemeralHub::new();
    let principal = hub.issue_principal_token("owner");
    let node = hub.issue_node_token("node-1");
    let workspace = temp_workspace();
    let run = hub
        .dispatch(
            &principal,
            DispatchEphemeralRequest {
                tenant_id: "t1".into(),
                channel_id: "c1".into(),
                thread_id: "th1".into(),
                node_id: "node-1".into(),
                objective: objective("fake", &workspace),
            },
        )
        .expect("dispatch");
    let claimed = hub.claim(&node).expect("claim").expect("queued run");
    assert_eq!(claimed.run_id, run.run_id);
    let status = execute_claimed_on_hub(&hub, &node, &claimed).expect("execute");
    assert_eq!(status, EphemeralStatus::Delivered);
    let messages = hub.thread_messages("th1");
    assert!(
        messages.iter().any(|m| m.body.contains("Ephemeral progress")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.author_id == "member-agent-1" && m.body.contains("Conclusion")),
        "{messages:?}"
    );
    assert_eq!(hub.get_run(&run.run_id).unwrap().state, "completed");
    // Cancel authz: node cannot cancel.
    assert!(hub.cancel(&node, &run.run_id).is_err());
    let _ = fs::remove_dir_all(workspace);
}

#[test]
fn real_local_shell_cli_through_server_hub() {
    use pharos_agent_session::{
        AdapterError, EphemeralProgress, EphemeralRunRequest, EphemeralVendor, ProcessOwnership,
        VendorCapabilities, VendorRunOutput, run_ephemeral,
    };
    use std::process::Command;

    let hub = MemoryEphemeralHub::new();
    let principal = hub.issue_principal_token("owner");
    let node = hub.issue_node_token("node-cli");
    let workspace = temp_workspace();
    struct ShellVendor;
    impl EphemeralVendor for ShellVendor {
        fn capabilities(&self) -> VendorCapabilities {
            VendorCapabilities {
                id: "shell",
                supports_native_resume: false,
                supports_multi_thread_session: false,
                headless_oneshot: true,
            }
        }
        fn run_once(
            &mut self,
            _prompt: &str,
            request: &EphemeralRunRequest,
        ) -> Result<VendorRunOutput, AdapterError> {
            // Real local CLI: /bin/sh (always present on unix CI/dev hosts).
            let output = Command::new("/bin/sh")
                .current_dir(&request.workspace)
                .arg("-c")
                .arg("printf '%s\\n' '```json'; printf '%s\\n' '{\"conclusion\":\"shell-cli\",\"changes\":[],\"artifacts\":[],\"open_issues\":[]}'; printf '%s\\n' '```'")
                .output()
                .map_err(|e| AdapterError::new(e.to_string()))?;
            Ok(VendorRunOutput {
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                exit_code: output.status.code(),
                recent_tools: vec!["shell".into()],
                context_percent: Some(1),
            })
        }
        fn teardown(&mut self) -> Result<(), AdapterError> {
            Ok(())
        }
    }

    let run = hub
        .dispatch(
            &principal,
            DispatchEphemeralRequest {
                tenant_id: "t1".into(),
                channel_id: "c1".into(),
                thread_id: "th-cli".into(),
                node_id: "node-cli".into(),
                objective: objective("fake", &workspace),
            },
        )
        .unwrap();
    let claimed = hub.claim(&node).unwrap().unwrap();
    let req = claimed.objective.to_run_request();
    let mut ownership = ProcessOwnership::default();
    let mut vendor = ShellVendor;
    hub.post_progress(
        &node,
        &claimed.run_id,
        &EphemeralProgress {
            status: EphemeralStatus::Starting,
            context_percent: None,
            recent_tools: vec![],
            attempt: 1,
        },
    )
    .unwrap();
    let result = run_ephemeral(&mut vendor, &mut ownership, &req);
    assert_eq!(result.status, EphemeralStatus::Delivered);
    hub.post_result(
        &node,
        &claimed.run_id,
        result.report.as_ref(),
        result.attempts,
        "",
        true,
    )
    .unwrap();
    assert!(hub
        .thread_messages("th-cli")
        .iter()
        .any(|m| m.body.contains("shell-cli")));
    let _ = hub.cancel(&principal, &run.run_id);
    let _ = fs::remove_dir_all(workspace);
}

#[test]
#[ignore = "PHAROS_EPHEMERAL_LIVE=1; real codex exec through Server hub"]
fn live_codex_through_server_hub() {
    if env::var("PHAROS_EPHEMERAL_LIVE").ok().as_deref() != Some("1") {
        return;
    }
    if resolve_on_path("codex").is_none() {
        eprintln!("codex missing");
        return;
    }
    let hub = MemoryEphemeralHub::new();
    let principal = hub.issue_principal_token("owner");
    let node = hub.issue_node_token("node-codex");
    let workspace = temp_workspace();
    let mut obj = objective("codex", &workspace);
    obj.timeout_seconds = Some(180);
    let run = hub
        .dispatch(
            &principal,
            DispatchEphemeralRequest {
                tenant_id: "t1".into(),
                channel_id: "c1".into(),
                thread_id: "th-codex".into(),
                node_id: "node-codex".into(),
                objective: obj,
            },
        )
        .unwrap();
    let claimed = hub.claim(&node).unwrap().unwrap();
    let status = execute_claimed_on_hub(&hub, &node, &claimed).unwrap();
    assert!(matches!(
        status,
        EphemeralStatus::Delivered | EphemeralStatus::Undelivered | EphemeralStatus::Failed
    ));
    assert!(!hub.thread_messages("th-codex").is_empty());
    let _ = run;
    let _ = Duration::from_secs(1);
    let _ = fs::remove_dir_all(workspace);
}
