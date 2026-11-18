//! Owned local IPC contract; no provider, webhook, credentials or user database.
use pharos_api::{ChatMessage, ConversationRef};
use pharos_grokbot::{RuntimeClient, reply_chat};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;

#[test]
fn explicit_grokbot_reply_keeps_exact_scope_author_capability_and_anchor() {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("rpc.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let scope = ConversationRef::thread("parent A/&", "child B/%");
    let response = json!({"id":"reply-stable","conversation":scope,"senderId":"grokbot","senderName":"Pharos","senderAvatarSeed":null,"text":"explicit answer","timestamp":"2026-11-17T00:00:00Z","receipt":"stored","targetMemberIds":[],"replyTo":{"messageId":"original","senderName":"Human","preview":"question"}});
    let handle = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for index in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut input = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut input)
                .unwrap();
            let request: Value = serde_json::from_str(&input).unwrap();
            requests.push(request.clone());
            let mut result = response.clone();
            if index == 2 {
                result["conversation"]["channelId"] = json!("wrong-parent");
            }
            writeln!(
                stream,
                "{}",
                json!({"jsonrpc":"2.0","id":request["id"],"result":result})
            )
            .unwrap();
        }
        requests
    });
    let client = RuntimeClient::new(&socket);
    let first: ChatMessage = reply_chat(
        &client,
        &scope,
        "original",
        "explicit answer",
        "synthetic-capability",
    )
    .unwrap();
    let again = reply_chat(
        &client,
        &scope,
        "original",
        "explicit answer",
        "synthetic-capability",
    )
    .unwrap();
    assert_eq!(first.id, again.id);
    assert_eq!(first.conversation, scope);
    let error = reply_chat(
        &client,
        &scope,
        "original",
        "explicit answer",
        "synthetic-capability",
    )
    .unwrap_err();
    assert!(!error.to_string().contains("synthetic-capability"));
    let requests = handle.join().unwrap();
    for request in requests {
        assert_eq!(request["method"], "chat.reply");
        assert_eq!(
            request["params"],
            json!({"conversation":{"kind":"thread","channelId":"parent A/&","threadId":"child B/%"},"asMember":"grokbot","text":"explicit answer","memberToken":"synthetic-capability","messageId":"original"})
        );
    }
}

#[test]
fn invalid_grokbot_reply_fails_before_socket_or_default_data_access() {
    let root = tempfile::tempdir().unwrap();
    let client = RuntimeClient::new(root.path().join("must-not-open"));
    for (scope, anchor, text, capability) in [
        (
            ConversationRef::thread("", "child"),
            "original",
            "answer",
            "synthetic",
        ),
        (
            ConversationRef::channel("parent"),
            "",
            "answer",
            "synthetic",
        ),
        (
            ConversationRef::channel("parent"),
            "original",
            " ",
            "synthetic",
        ),
        (ConversationRef::channel("parent"), "original", "answer", ""),
    ] {
        let error = reply_chat(&client, &scope, anchor, text, capability).unwrap_err();
        assert!(error.to_string().contains("explicit chat reply"));
        assert!(!error.to_string().contains("synthetic"));
    }
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}
