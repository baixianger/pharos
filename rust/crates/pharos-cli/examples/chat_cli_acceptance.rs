//! Owned CLI + real backend-process restart acceptance, with simulated Sessions.
//! Usage: cargo run -p pharos-cli --example chat_cli_acceptance -- NEW_OUTPUT ABSOLUTE_CLI
use pharos_http::{RealOptions, build_real_app_state};
use pharos_web::{AuthToken, resolve_webui_dir, serve_ephemeral_with_token};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
};
const OWNER: &str = "non-secret-owned-cli-restart-fixture";
struct Backend(Child, PathBuf);
impl Drop for Backend {
    fn drop(&mut self) {
        use std::os::unix::process::ExitStatusExt;
        let pid = self.0.id();
        let kill_error = match self.0.try_wait() {
            Ok(Some(_)) => None,
            _ => self.0.kill().err().map(|error| error.to_string()),
        };
        let waited = self.0.wait();
        let record = match &waited {
            Ok(status) => {
                json!({"pid":pid,"waitObserved":true,"exitCode":status.code(),"signal":status.signal(),"killError":kill_error,"ownership":"parent Child handle"})
            }
            Err(error) => {
                json!({"pid":pid,"waitObserved":false,"error":error.to_string(),"killError":kill_error,"ownership":"parent Child handle"})
            }
        };
        write_json(&self.1, &record);
        assert!(waited.is_ok(), "owned backend exit was not observed");
    }
}
fn write_json(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}
fn private_file(path: &Path, body: &str) {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(body.as_bytes()).unwrap();
}
fn cli(
    binary: &Path,
    output: &Path,
    base: &str,
    token_file: &Path,
    owner: bool,
    args: &[&str],
    expected: i32,
) -> Value {
    let result = Command::new(binary)
        .env_clear()
        .env("HOME", output.join("home"))
        .args(args)
        .args([
            "--base-url",
            base,
            if owner {
                "--owner-token-file"
            } else {
                "--token-file"
            },
            token_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(expected),
        "CLI status mismatch: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    if expected == 0 {
        serde_json::from_slice(&result.stdout).unwrap()
    } else {
        assert!(result.stdout.is_empty());
        json!({"exitCode":expected,"stderr":String::from_utf8(result.stderr).unwrap()})
    }
}
async fn backend(output: &Path, generation: &str) -> (Backend, Value) {
    let child = Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("HOME", output.join("home"))
        .arg("serve")
        .arg(output)
        .arg(generation)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(output.join(format!("backend-{generation}.log"))).unwrap())
        .spawn()
        .unwrap();
    let mut guard = Backend(
        child,
        output.join(format!("backend-exit-{generation}.json")),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        if let Ok(body) = fs::read(output.join("ready.json"))
            && let Ok(ready) = serde_json::from_slice::<Value>(&body)
            && ready["generation"] == generation
        {
            return (guard, ready);
        }
        assert!(
            guard.0.try_wait().unwrap().is_none(),
            "owned backend exited; inspect retained backend log"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "owned backend startup timed out"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}
async fn serve(output: &Path, generation: &str) {
    let fixture: Value =
        serde_json::from_slice(&fs::read(output.join("fixture.json")).unwrap()).unwrap();
    assert_eq!(fixture["kind"], "owned-cli-chat-fixture");
    let mut state = build_real_app_state(RealOptions::new(output.join("data"))).unwrap();
    state.sessions = Arc::new(pharos_http::FakeSessionService::new(state.events.clone()));
    let mut events = state.events.subscribe();
    let event_path = output.join(format!("events-{generation}.jsonl"));
    tokio::spawn(async move {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(event_path)
            .unwrap();
        loop {
            match events.recv().await {
                Ok(event) => {
                    writeln!(file, "{}", serde_json::to_string(&event).unwrap()).unwrap();
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(count)) => {
                    panic!("lost {count} fixture events")
                }
                Err(_) => break,
            }
        }
    });
    let (addr, server) = serve_ephemeral_with_token(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pharos-web/testdata/static"),
        state,
        Some(AuthToken::new(OWNER).unwrap()),
    )
    .await
    .unwrap();
    write_json(
        &output.join("ready.json"),
        &json!({"generation":generation,"pid":std::process::id(),"baseUrl":format!("http://{addr}")}),
    );
    server.await.unwrap();
}
#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("serve") {
        assert_eq!(args.len(), 3);
        serve(Path::new(&args[1]), &args[2]).await;
        return;
    }
    assert_eq!(
        args.len(),
        2,
        "explicit NEW_OUTPUT and absolute CLI binary required"
    );
    let output = PathBuf::from(&args[0]);
    let binary = PathBuf::from(&args[1]);
    assert!(output.is_absolute() && binary.is_absolute() && binary.is_file());
    fs::create_dir(&output).expect("refuse to replace prior evidence");
    write_json(
        &output.join("fixture.json"),
        &json!({"kind":"owned-cli-chat-fixture","provider":"disabled; metadata-only FakeSessionService","realAgentExecuted":false}),
    );
    let owner_file = output.join("owner.fixture-token");
    private_file(&owner_file, OWNER);
    let (first_backend, first_ready) = backend(&output, "1").await;
    let base = first_ready["baseUrl"].as_str().unwrap();
    let c = cli(
        &binary,
        &output,
        base,
        &owner_file,
        true,
        &[
            "channel",
            "create",
            "--title",
            "Owned CLI restart",
            "--member",
            "grokbot",
            "--idempotency-key",
            "channel",
        ],
        0,
    );
    let channel = c["channelId"].as_str().unwrap();
    let other = cli(
        &binary,
        &output,
        base,
        &owner_file,
        true,
        &[
            "channel",
            "create",
            "--title",
            "Other parent",
            "--idempotency-key",
            "other",
        ],
        0,
    );
    let mut destinations = vec![(
        vec!["channel".to_owned(), "--channel".into(), channel.to_owned()],
        "MAIN_CLI_RESTART_MARKER",
        json!({"kind":"channel","channelId":channel}),
    )];
    for (key, marker) in [
        ("a", "CHILD_A_CLI_RESTART_MARKER"),
        ("b", "CHILD_B_CLI_RESTART_MARKER"),
    ] {
        let t = cli(
            &binary,
            &output,
            base,
            &owner_file,
            true,
            &[
                "thread",
                "create",
                "--channel",
                channel,
                "--title",
                key,
                "--idempotency-key",
                key,
            ],
            0,
        );
        let id = t["threadId"].as_str().unwrap();
        destinations.push((
            vec![
                "thread".into(),
                "--channel".into(),
                channel.into(),
                "--thread".into(),
                id.into(),
            ],
            marker,
            json!({"kind":"thread","channelId":channel,"threadId":id}),
        ));
    }
    let command = |destination: &[String], operation: &str, extras: &[&str]| -> Vec<String> {
        let mut values = vec![destination[0].clone(), operation.to_owned()];
        values.extend_from_slice(&destination[1..]);
        values.extend(extras.iter().map(|s| (*s).to_owned()));
        values
    };
    let invoke = |base: &str, token: &Path, owner: bool, args: &[String], expected| {
        cli(
            &binary,
            &output,
            base,
            token,
            owner,
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            expected,
        )
    };
    let mut originals = Vec::new();
    for (destination, marker, scope) in &destinations {
        let args = command(
            destination,
            "send",
            &[
                "--text",
                marker,
                "--idempotency-key",
                "same-key-every-scope",
            ],
        );
        let message = invoke(base, &owner_file, true, &args, 0);
        assert_eq!(&message["conversation"], scope);
        originals.push(message);
    }
    let member_file = output.join("grokbot.fixture-token");
    let a = &destinations[1].0;
    let joined = invoke(
        base,
        &owner_file,
        true,
        &command(
            a,
            "join",
            &[
                "--as",
                "grokbot",
                "--nick",
                "Pharos",
                "--session",
                "fake-session-1",
                "--token-out",
                member_file.to_str().unwrap(),
            ],
        ),
        0,
    );
    assert!(joined.get("memberToken").is_none());
    assert_eq!(joined["projectAssociation"], "linked");
    let original_id = originals[1]["id"].as_str().unwrap();
    let reply_args = command(
        a,
        "reply",
        &[
            "--as",
            "grokbot",
            "--message",
            original_id,
            "--text",
            "GROKBOT_CLI_RESTART_REPLY",
        ],
    );
    let reply = invoke(base, &member_file, false, &reply_args, 0);
    let same = invoke(base, &member_file, false, &reply_args, 0);
    assert_eq!(reply["id"], same["id"]);
    assert_eq!(reply["conversation"], destinations[1].2);
    let wrong_main = invoke(
        base,
        &member_file,
        false,
        &command(
            &destinations[0].0,
            "reply",
            &[
                "--as",
                "grokbot",
                "--message",
                originals[0]["id"].as_str().unwrap(),
                "--text",
                "MUST_NOT_PUBLISH",
            ],
        ),
        1,
    );
    let mut wrong_parent_args = reply_args.clone();
    wrong_parent_args[3] = other["channelId"].as_str().unwrap().to_owned();
    let wrong_parent = invoke(base, &member_file, false, &wrong_parent_args, 1);
    invoke(
        base,
        &owner_file,
        true,
        &command(
            a,
            "ack",
            &["--as", "human", "--message", reply["id"].as_str().unwrap()],
        ),
        0,
    );
    drop(first_backend);
    let (second_backend, second_ready) = backend(&output, "2").await;
    assert_ne!(first_ready["pid"], second_ready["pid"]);
    let base = second_ready["baseUrl"].as_str().unwrap();
    let retry_after_restart = invoke(base, &member_file, false, &reply_args, 0);
    assert_eq!(reply["id"], retry_after_restart["id"]);
    let mut streams = Vec::new();
    for (index, (destination, marker, scope)) in destinations.iter().enumerate() {
        let transcript = invoke(
            base,
            &owner_file,
            true,
            &command(destination, "read", &[]),
            0,
        );
        let messages = transcript["messages"].as_array().unwrap();
        assert_eq!(messages.len(), if index == 1 { 2 } else { 1 });
        assert_eq!(messages[0]["text"], *marker);
        assert!(messages.iter().all(|m| &m["conversation"] == scope));
        streams.push(json!({"scope":scope,"messages":messages}));
    }
    let channel_state = invoke(base, &owner_file, true, &command(a, "get", &[]), 0);
    assert_eq!(channel_state["unreadCount"], 0);
    invoke(
        base,
        &owner_file,
        true,
        &command(&destinations[0].0, "leave", &["--as", "grokbot"]),
        0,
    );
    let revoked = invoke(base, &member_file, false, &reply_args, 1);
    let legacy = cli(
        &binary,
        &output,
        base,
        &owner_file,
        true,
        &[
            "thread",
            "reply",
            "--thread",
            "old-group",
            "--as",
            "grokbot",
            "--text",
            "MUST_NOT_PUBLISH",
            "--message",
            "unknown",
        ],
        2,
    );
    drop(second_backend);
    let artifact = json!({"proofVersion":2,"kind":"CLI and owned backend-process restart acceptance","provider":"metadata-only simulated Sessions; no real provider or cross-host execution","backendProcesses":[first_ready,second_ready],"streams":streams,"replyId":reply["id"],"retryAfterRestartId":retry_after_restart["id"],"readCursorPersisted":true,"wrongMain":wrong_main,"wrongParent":wrong_parent,"revoked":revoked,"legacyCommand":legacy,"sqlite":"data/mesh/replica.sqlite3"});
    write_json(&output.join("acceptance.json"), &artifact);
    println!(
        "{}",
        json!({"artifact":output.join("acceptance.json"),"streamCounts":[1,2,1],"backendProcessRestarted":true})
    );
}
