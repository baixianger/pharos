use std::process::Command;
#[test]
fn retired_grokbot_queue_cannot_open_a_default_or_requested_database() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("must-not-create");
    let output = Command::new(env!("CARGO_BIN_EXE_pharos"))
        .env_clear()
        .env("HOME", root.path())
        .args(["grokbot", "serve", "--data-dir", data.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("verified Session"), "{error}");
    assert!(error.contains("--channel"), "{error}");
    assert!(!data.exists());
    assert!(!root.path().join("Library").exists());
}
#[test]
fn legacy_thread_without_parent_fails_before_files_credentials_or_data_access() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("must-not-create");
    let poison = root.path().join("must-not-read");
    let output = Command::new(env!("CARGO_BIN_EXE_pharos"))
        .env_clear()
        .env("HOME", root.path())
        .args([
            "thread",
            "reply",
            "--thread",
            "old-group",
            "--as",
            "agent",
            "--text-file",
            poison.to_str().unwrap(),
            "--token-file",
            poison.to_str().unwrap(),
            "--data-dir",
            data.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("--channel"), "{error}");
    assert!(error.contains("Channel"), "{error}");
    assert!(!data.exists());
    assert!(!poison.exists());
}

use pharos_chat::{ChatService, ConversationRef, SendChatMessageRequest, SenderIdentity};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
const OWNER: &str = "non-secret-cli-owned-fixture";
fn private_file(path: &Path, value: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    f.write_all(value.as_bytes()).unwrap();
}
async fn run(args: Vec<String>, home: PathBuf) -> std::process::Output {
    tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_pharos"))
            .env_clear()
            .env("HOME", home)
            .args(args)
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}
fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}
async fn success(values: &[&str], base: &str, owner: &Path, home: &Path) -> Value {
    let mut a = args(values);
    a.extend(args(&[
        "--base-url",
        base,
        "--owner-token-file",
        owner.to_str().unwrap(),
    ]));
    let out = run(a, home.into()).await;
    assert!(
        out.status.success(),
        "CLI request failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
// Explicit metadata-only remote source. No remote machine or provider runs.
struct ResourceRemoteSource {
    host: &'static str,
    source: std::sync::Arc<pharos_http::FakeSessionService>,
    missing_cwd: bool,
}
impl ResourceRemoteSource {
    fn scoped(&self, mut summary: pharos_api::SessionSummary) -> pharos_api::SessionSummary {
        summary.machine_id = self.host.into();
        if self.missing_cwd {
            summary.workspace_path.clear();
        }
        summary
    }
}
#[async_trait::async_trait]
impl pharos_session::remote::RemoteSessionSource for ResourceRemoteSource {
    fn host_device_id(&self) -> &str {
        self.host
    }
    async fn list_sessions(
        &self,
    ) -> Result<Vec<pharos_api::SessionSummary>, pharos_api::PharosApiError> {
        use pharos_http::SessionService;
        Ok(self
            .source
            .list_sessions()
            .await?
            .into_iter()
            .map(|s| self.scoped(s))
            .collect())
    }
    async fn get_session(
        &self,
        id: &str,
    ) -> Result<pharos_api::SessionSummary, pharos_api::PharosApiError> {
        use pharos_http::SessionService;
        Ok(self.scoped(self.source.get_session(id).await?))
    }
    async fn list_history(
        &self,
        _: &str,
    ) -> Result<Vec<pharos_api::CanonicalTurn>, pharos_api::PharosApiError> {
        Err(pharos_api::PharosApiError::OperationFailed {
            message: "metadata-only test source".into(),
        })
    }
    async fn send_message(
        &self,
        _: &str,
        _: pharos_api::SendSessionMessageRequest,
    ) -> Result<pharos_api::CanonicalTurn, pharos_api::PharosApiError> {
        Err(pharos_api::PharosApiError::OperationFailed {
            message: "metadata-only test source".into(),
        })
    }
    async fn steer(
        &self,
        _: &str,
        _: pharos_api::SteerSessionRequest,
    ) -> Result<(), pharos_api::PharosApiError> {
        Err(pharos_api::PharosApiError::OperationFailed {
            message: "metadata-only test source".into(),
        })
    }
    async fn resolve_approval(
        &self,
        _: &str,
        _: pharos_api::ResolveApprovalRequest,
    ) -> Result<(), pharos_api::PharosApiError> {
        Err(pharos_api::PharosApiError::OperationFailed {
            message: "metadata-only test source".into(),
        })
    }
}

struct Server {
    root: tempfile::TempDir,
    state: pharos_http::AppState,
    url: String,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.server.abort();
    }
}
async fn serve() -> Server {
    let root = tempfile::tempdir().unwrap();
    let mut state =
        pharos_http::build_real_app_state(pharos_http::RealOptions::new(root.path().join("data")))
            .unwrap();
    let local = std::sync::Arc::new(pharos_http::FakeSessionService::new(state.events.clone()));
    state.sessions = std::sync::Arc::new(pharos_http::services::RemoteSessionMergedService::new(
        local.clone(),
        vec![
            std::sync::Arc::new(ResourceRemoteSource {
                host: "cli-remote",
                source: local.clone(),
                missing_cwd: false,
            }),
            std::sync::Arc::new(ResourceRemoteSource {
                host: "cli-unknown",
                source: local,
                missing_cwd: true,
            }),
        ],
    ));
    let (addr, server) = pharos_web::serve_ephemeral_with_token(
        pharos_web::resolve_webui_dir(None).unwrap(),
        state.clone(),
        Some(pharos_web::AuthToken::new(OWNER).unwrap()),
    )
    .await
    .unwrap();
    Server {
        root,
        state,
        url: format!("http://{addr}"),
        server,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn executable_cli_round_trip_keeps_main_and_two_children_separate() {
    let f = serve().await;
    let owner = f.root.path().join("owner.token");
    private_file(&owner, OWNER);
    let home = f.root.path().join("empty-home");
    let c = success(
        &[
            "channel",
            "create",
            "--title",
            "CLI Channel",
            "--member",
            "agent",
            "--idempotency-key",
            "channel",
        ],
        &f.url,
        &owner,
        &home,
    )
    .await;
    let channel = c["channelId"].as_str().unwrap();
    let mut scopes = vec![(None, "MAIN_CLI_MARKER")];
    let mut children = vec![];
    for (key, marker) in [("a", "CHILD_A_CLI_MARKER"), ("b", "CHILD_B_CLI_MARKER")] {
        let t = success(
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
            &f.url,
            &owner,
            &home,
        )
        .await;
        let thread = t["threadId"].as_str().unwrap().to_owned();
        children.push(thread.clone());
        scopes.push((Some(thread), marker));
    }
    assert_eq!(
        success(&["channel", "list"], &f.url, &owner, &home).await["channels"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        success(
            &["thread", "list", "--channel", channel],
            &f.url,
            &owner,
            &home
        )
        .await["threads"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    for (thread, marker) in &scopes {
        let mut command = vec![
            if thread.is_some() {
                "thread"
            } else {
                "channel"
            },
            "send",
            "--channel",
            channel,
            "--text",
            marker,
            "--idempotency-key",
            "same-key",
        ];
        if let Some(thread) = thread {
            command.extend(["--thread", thread]);
        }
        let message = success(&command, &f.url, &owner, &home).await;
        assert_eq!(message["targetMemberIds"], json!([]));
        assert_eq!(message["receipt"], "stored");
        assert_eq!(message["conversation"]["channelId"], channel);
        if let Some(thread) = thread {
            assert_eq!(message["conversation"]["threadId"], *thread);
        }
        command = vec![
            if thread.is_some() {
                "thread"
            } else {
                "channel"
            },
            "read",
            "--channel",
            channel,
        ];
        if let Some(thread) = thread {
            command.extend(["--thread", thread]);
        }
        let history = success(&command, &f.url, &owner, &home).await;
        assert_eq!(history["messages"].as_array().unwrap().len(), 1);
        assert_eq!(history["messages"][0]["text"], *marker);
    }
    let token_out = f.root.path().join("new-agent.token");
    let joined = success(
        &[
            "channel",
            "join",
            "--channel",
            channel,
            "--as",
            "outside",
            "--token-out",
            token_out.to_str().unwrap(),
        ],
        &f.url,
        &owner,
        &home,
    )
    .await;
    assert!(joined.get("memberToken").is_none());
    assert_eq!(joined["deliveryStatus"], "pending_binding");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&token_out).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let db = rusqlite::Connection::open(pharos_chat::resolve_db_path(&f.root.path().join("data")))
        .unwrap();
    let counts: Vec<(Option<String>, i64)> = db
        .prepare("SELECT thread_id,count(*) FROM chat_messages GROUP BY thread_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(counts.len(), 3);
    assert!(counts.iter().all(|(_, n)| *n == 1));
    assert!(!home.join("Library").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn generated_wake_reply_instruction_is_actually_executed_and_scope_checked() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data with ' quotes");
    let state = pharos_http::build_real_app_state(pharos_http::RealOptions::new(&data)).unwrap();
    let store = state.chat_store.as_ref().unwrap().clone();
    let channel = store
        .create_channel("Generated command", &[], &["agent".into()], "c")
        .unwrap();
    let other = store.create_channel("Other", &[], &[], "o").unwrap();
    let child = store
        .create_thread(&channel.channel_id, "Child", None, &[], "t")
        .unwrap();
    let scope = ConversationRef::thread(&channel.channel_id, &child.thread_id);
    store
        .bind_chat_member(
            &scope,
            "agent",
            &pharos_chat::MemberSessionTarget {
                host_id: "local".into(),
                provider: "explicit-simulation".into(),
                session_id: "owned-session".into(),
            },
        )
        .unwrap();
    let original = store
        .send_message(
            &scope,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "origin".into(),
                target_member_ids: vec!["agent".into()],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap();
    let claimed = store
        .claim_chat_wake(&scope, &original.id, "agent", None)
        .unwrap()
        .unwrap();
    let capability = store
        .issue_chat_wake_token(&scope, &claimed, 600.0)
        .unwrap();
    let token_file =
        pharos_http::services::thread_delivery::wake_member_token_file_path(&data, &claimed);
    std::fs::create_dir_all(token_file.parent().unwrap()).unwrap();
    private_file(&token_file, &capability);
    let (addr, server) = pharos_web::serve_ephemeral_with_token(
        pharos_web::resolve_webui_dir(None).unwrap(),
        state,
        Some(pharos_web::AuthToken::new(OWNER).unwrap()),
    )
    .await
    .unwrap();
    let base = format!("http://{addr}");
    std::fs::write(data.join("public-base-url"), format!("{base}\n")).unwrap();
    let text_file = root.path().join("reply with ' quotes.txt");
    std::fs::write(&text_file, "GENERATED_CHILD_REPLY_MARKER").unwrap();
    let prompt = pharos_http::services::thread_delivery::build_direct_chat_delivery_prompt(
        &scope,
        "Child",
        &original.id,
        "agent",
        "human",
        "Human",
        "origin",
        false,
        Some(&token_file),
        Some(&data),
    );
    assert!(!prompt.contains(&capability));
    let instruction = prompt
        .split("To reply, write a text file and run:\n")
        .nth(1)
        .unwrap()
        .lines()
        .next()
        .unwrap();
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let command = instruction
        .replacen(
            "pharos ",
            &format!("{} ", quote(env!("CARGO_BIN_EXE_pharos"))),
            1,
        )
        .replace(
            "/absolute/path/reply.txt",
            &quote(text_file.to_str().unwrap()),
        );
    let home = root.path().join("home");
    let execution = tokio::task::spawn_blocking(move || {
        Command::new("/bin/sh")
            .env_clear()
            .env("HOME", home)
            .arg("-c")
            .arg(command)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(
        execution.status.success(),
        "generated instruction failed: {}",
        String::from_utf8_lossy(&execution.stderr)
    );
    assert!(!String::from_utf8_lossy(&execution.stdout).contains(&capability));
    let reply: Value = serde_json::from_slice(&execution.stdout).unwrap();
    assert_eq!(reply["conversation"], json!(scope));
    assert_eq!(reply["replyTo"]["messageId"], original.id);
    assert!(reply["id"].as_str().unwrap().starts_with("reply-"));
    let reply_args = |parent: &str| {
        args(&[
            "thread",
            "reply",
            "--channel",
            parent,
            "--thread",
            &child.thread_id,
            "--as",
            "agent",
            "--message",
            &original.id,
            "--text-file",
            text_file.to_str().unwrap(),
            "--token-file",
            token_file.to_str().unwrap(),
            "--data-dir",
            data.to_str().unwrap(),
        ])
    };
    let wrong = run(reply_args(&other.channel_id), root.path().join("home")).await;
    assert!(!wrong.status.success());
    let repeat = run(reply_args(&channel.channel_id), root.path().join("home")).await;
    assert!(repeat.status.success());
    let repeated: Value = serde_json::from_slice(&repeat.stdout).unwrap();
    assert_eq!(reply["id"], repeated["id"]);
    store.revoke_chat_member_tokens(&scope, "agent").unwrap();
    let stale = run(reply_args(&channel.channel_id), root.path().join("home")).await;
    assert!(!stale.status.success());
    assert_eq!(store.list_messages(&scope, None, None).unwrap().len(), 2);
    assert!(
        store
            .list_messages(&ConversationRef::channel(&channel.channel_id), None, None)
            .unwrap()
            .is_empty()
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_enrollment_links_local_and_remote_projects_without_guessing_unknown_cwd() {
    let f = serve().await;
    let owner = f.root.path().join("project-owner.token");
    private_file(&owner, OWNER);
    let home = f.root.path().join("home");
    let db = rusqlite::Connection::open(pharos_chat::resolve_db_path(&f.root.path().join("data")))
        .unwrap();
    db.execute(
        "INSERT INTO projects VALUES('manual-cli','Manual GitHub repository','',?1)",
        [r#"{"repositoryUrl":"https://github.com/pai/manual"}"#],
    )
    .unwrap();
    let c = success(
        &[
            "channel",
            "create",
            "--title",
            "Resources",
            "--project",
            "manual-cli",
            "--idempotency-key",
            "resources",
        ],
        &f.url,
        &owner,
        &home,
    )
    .await;
    let channel = c["channelId"].as_str().unwrap();
    for (member, session, expected) in [
        ("local-agent", "fake-session-1", "linked"),
        ("remote-agent", "peer:cli-remote:fake-session-1", "linked"),
        (
            "unknown-agent",
            "peer:cli-unknown:fake-session-1",
            "unknown",
        ),
    ] {
        let token = f.root.path().join(format!("{member}.token"));
        let joined = success(
            &[
                "channel",
                "join",
                "--channel",
                channel,
                "--as",
                member,
                "--session",
                session,
                "--token-out",
                token.to_str().unwrap(),
            ],
            &f.url,
            &owner,
            &home,
        )
        .await;
        assert_eq!(joined["projectAssociation"], expected);
        assert_eq!(
            joined["associatedProjectId"].is_string(),
            expected == "linked"
        );
    }
    let links = success(
        &["channel", "get", "--channel", channel],
        &f.url,
        &owner,
        &home,
    )
    .await["projectIds"]
        .clone();
    assert_eq!(links.as_array().unwrap().len(), 3);
    assert!(links.as_array().unwrap().contains(&json!("manual-cli")));
    let locations:Vec<(String,String,String)>=db.prepare("SELECT host_device_id,project_id,checkout_path FROM project_checkouts ORDER BY host_device_id").unwrap().query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap().collect::<Result<_,_>>().unwrap();
    assert_eq!(locations.len(), 2);
    assert_ne!(locations[0].0, locations[1].0);
    assert_ne!(locations[0].1, locations[1].1);
    assert_eq!(locations[0].2, locations[1].2);
    let binding = success(
        &[
            "channel",
            "bind",
            "--channel",
            channel,
            "--as",
            "local-agent",
            "--session",
            "fake-session-1",
        ],
        &f.url,
        &owner,
        &home,
    )
    .await;
    let repeated = success(
        &[
            "channel",
            "bind",
            "--channel",
            channel,
            "--as",
            "local-agent",
            "--session",
            "fake-session-1",
        ],
        &f.url,
        &owner,
        &home,
    )
    .await;
    assert_eq!(binding["version"], repeated["version"]);
    assert_eq!(
        db.query_row("SELECT count(*) FROM project_checkouts", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    let retry_file = f.root.path().join("retry.token");
    let mut retry = args(&[
        "channel",
        "join",
        "--channel",
        channel,
        "--as",
        "remote-agent",
        "--session",
        "peer:cli-remote:fake-session-1",
        "--token-out",
        retry_file.to_str().unwrap(),
        "--base-url",
        &f.url,
        "--owner-token-file",
        owner.to_str().unwrap(),
    ]);
    let out = run(std::mem::take(&mut retry), home.clone()).await;
    assert!(!out.status.success());
    assert_eq!(
        db.query_row("SELECT count(*) FROM projects", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
    success(
        &[
            "channel",
            "leave",
            "--channel",
            channel,
            "--as",
            "remote-agent",
        ],
        &f.url,
        &owner,
        &home,
    )
    .await;
    assert_eq!(
        success(
            &["channel", "get", "--channel", channel],
            &f.url,
            &owner,
            &home
        )
        .await["projectIds"],
        links
    );
    let projects = success(&["channel", "list"], &f.url, &owner, &home).await;
    assert_eq!(projects["channels"][0]["projectIds"], links);
    // Server metadata remains the sole source; no folder was registered for cli-unknown.
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM project_checkouts WHERE host_device_id='cli-unknown'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert!(!f.state.sessions.list_sessions().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn executable_cli_saves_a_read_grant_privately_and_reads_without_joining() {
    let f = serve().await;
    let store = f.state.chat_store.as_ref().unwrap();
    let c = store
        .create_channel("CLI read", &[], &["reader".into()], "read-c")
        .unwrap();
    let t = store
        .create_thread(&c.channel_id, "CLI child", None, &[], "read-t")
        .unwrap();
    let parent = ConversationRef::channel(&c.channel_id);
    let child = ConversationRef::thread(&c.channel_id, &t.thread_id);
    store
        .send_message(
            &child,
            &SenderIdentity {
                member_id: "human".into(),
                nick: "Human".into(),
            },
            SendChatMessageRequest {
                text: "public history marker".into(),
                target_member_ids: vec![],
                reply_to_message_id: None,
                idempotency_key: None,
            },
        )
        .unwrap();
    let parent_file = f.root.path().join("parent.token");
    private_file(
        &parent_file,
        &store.issue_chat_member_token(&parent, "reader").unwrap(),
    );
    let output_file = f.root.path().join("read.token");
    let a = args(&[
        "thread",
        "read-capability",
        "--channel",
        &c.channel_id,
        "--thread",
        &t.thread_id,
        "--as",
        "reader",
        "--token-file",
        parent_file.to_str().unwrap(),
        "--token-out",
        output_file.to_str().unwrap(),
        "--base-url",
        &f.url,
    ]);
    let out = run(a, f.root.path().into()).await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["permission"], "read");
    assert!(value.get("memberToken").is_none());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&output_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let token = std::fs::read_to_string(&output_file).unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains(token.trim()));
    assert!(!String::from_utf8_lossy(&out.stderr).contains(token.trim()));
    let read = args(&[
        "thread",
        "read",
        "--channel",
        &c.channel_id,
        "--thread",
        &t.thread_id,
        "--token-file",
        output_file.to_str().unwrap(),
        "--base-url",
        &f.url,
    ]);
    let out = run(read, f.root.path().into()).await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["messages"][0]["text"], "public history marker");
    let send = args(&[
        "thread",
        "send",
        "--channel",
        &c.channel_id,
        "--thread",
        &t.thread_id,
        "--text",
        "denied",
        "--token-file",
        output_file.to_str().unwrap(),
        "--base-url",
        &f.url,
    ]);
    assert_eq!(run(send, f.root.path().into()).await.status.code(), Some(1));
    assert!(
        !store
            .chat_members(&child)
            .unwrap()
            .iter()
            .any(|m| m["memberId"] == "reader")
    );
    assert_eq!(store.list_messages(&child, None, None).unwrap().len(), 1);
}
