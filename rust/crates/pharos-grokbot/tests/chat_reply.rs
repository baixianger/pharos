//! Error redaction across the explicit producer's local IPC boundary.
use pharos_api::ConversationRef;
use pharos_grokbot::{RuntimeClient, reply_chat};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;

#[test]
fn runtime_denial_cannot_echo_a_capability_or_response_body_to_the_caller() {
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("rpc.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let handler = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut input = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut input)
            .unwrap();
        let request: Value = serde_json::from_str(&input).unwrap();
        writeln!(stream, "{}", json!({"jsonrpc":"2.0","id":request["id"],"error":{"message":"untrusted error includes synthetic-sensitive-capability and private response"}})).unwrap();
    });
    let error = reply_chat(
        &RuntimeClient::new(&socket),
        &ConversationRef::channel("parent"),
        "original",
        "answer",
        "synthetic-sensitive-capability",
    )
    .unwrap_err();
    handler.join().unwrap();
    let detail = error.to_string();
    assert!(detail.contains("outcome unconfirmed"));
    assert!(!detail.contains("synthetic-sensitive-capability"));
    assert!(!detail.contains("private response"));
}
