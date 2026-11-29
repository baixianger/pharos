//! Loopback mock dsh Gateway servers for adapter tests.
//!
//! Everything here is a *shape* mock: the exact captured Gateway frames
//! (open/ready/waterfall), the `/connect` cookie requirement, and a tiny HTTP
//! Host that records `$events/result` RPC bodies. No secrets, no live dsh.

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::http::StatusCode;

use crate::mux::REMOTE_STREAM_MUX_PATH;

/// Cookie returned by the mock `/connect` and required by the mock mux.
pub(crate) const PEER_COOKIE: &str = "dsh_peer=fixture-peer";
/// Captured `$events` ready-frame generation id (real capture, line 5).
pub(crate) const READY_CLIENT_ID: &str = "e23be0e3-97ba-49cb-81d8-0c6c7b05edc0";
/// Captured `user-questions/request` waterfall event id (real capture).
pub(crate) const WATERFALL_EVENT_ID: &str = "79e47121-02b6-4988-88a0-e61cc7a76379";
/// Captured waterfall `agentId` (the dsh session id).
pub(crate) const AGENT_ID: &str = "session-a00e0d8d-2153-47fb-9501-6874726ce02c";

/// Script for the mock mux connection.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MockMuxScript {
    /// Send the captured `ready` item as the first `$events` item.
    pub ready: bool,
    /// Send one captured-shape `user-questions/request` waterfall afterwards.
    pub waterfall: bool,
    /// Send a mux `{type:"error",streamId,error}` after the ready frame.
    pub stream_error: bool,
    /// Send a `$events` `cancel` for this `eventId` after the waterfall.
    pub cancel_event_id: Option<&'static str>,
    /// Reject the upgrade with 401 unless the `/connect` cookie is presented.
    pub require_cookie: bool,
}

/// Captured ready item: `{type:"item",streamId,value:{type:"ready",clientId,host}}`.
pub(crate) fn ready_item(stream_id: &str) -> Value {
    json!({
        "type": "item",
        "streamId": stream_id,
        "value": {
            "type": "ready",
            "clientId": READY_CLIENT_ID,
            "host": { "home": "/home/box" },
        }
    })
}

/// Captured-shape question waterfall with a dummy, secret-free question.
pub(crate) fn question_item(stream_id: &str) -> Value {
    json!({
        "type": "item",
        "streamId": stream_id,
        "value": {
            "type": "waterfall",
            "event": "user-questions/request",
            "eventId": WATERFALL_EVENT_ID,
            "agentId": AGENT_ID,
            "request": {
                "questions": [
                    {
                        "id": "config_format",
                        "question": "Which config format should `keyring-lite` write?",
                        "header": "Config Format",
                        "options": [
                            { "label": "json (Recommended)" },
                            { "label": "toml" }
                        ]
                    },
                    {
                        "id": "features",
                        "question": "Which features should be enabled?",
                        "options": [{ "label": "greeting" }],
                        "multiSelect": true
                    }
                ]
            }
        }
    })
}

/// A tiny HTTP Host that serves `/connect` (with the fixture cookie) and
/// records every other request as `"<path> <body>"` on the returned channel.
/// `/api/*` requests get the real Gateway RPC success envelope.
pub(crate) fn mock_http_host() -> (u16, Receiver<String>, JoinHandle<()>) {
    mock_http_host_with_page(None)
}

pub(crate) fn mock_http_host_with_page(page: Option<&'static str>) -> (u16, Receiver<String>, JoinHandle<()>) {
    mock_http_host_with_reply(page, None)
}

pub(crate) fn mock_http_host_with_reply(page: Option<&'static str>, event_reply: Option<&'static str>) -> (u16, Receiver<String>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock http host");
    let port = listener.local_addr().expect("mock http addr").port();
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let tx = tx.clone();
            thread::spawn(move || {
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end = loop {
                    if let Some(index) = find_subsequence(&buffer, b"\r\n\r\n") {
                        break index + 4;
                    }
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                    }
                };
                let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
                let mut lines = head.split("\r\n");
                let request_line = lines.next().unwrap_or_default().to_string();
                let mut content_length = 0usize;
                for line in lines {
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        content_length = value.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = buffer[header_end..].to_vec();
                while body.len() < content_length {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => body.extend_from_slice(&chunk[..read]),
                    }
                }
                let request_path = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                if request_path.starts_with("/connect") {
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nSet-Cookie: {PEER_COOKIE}; Path=/\r\n\
                         Content-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(response.as_bytes());
                    return;
                }
                let _ = tx.send(format!(
                    "{request_path} {}",
                    String::from_utf8_lossy(&body[..body.len().min(content_length)])
                ));
                if request_path == "/api/$events/result" && event_reply == Some("__DROP_ACK__") {
                    return;
                }
                let rpc_id = serde_json::from_slice::<serde_json::Value>(&body[..body.len().min(content_length)]).ok().and_then(|value| value.get("rpcId").cloned()).unwrap_or(serde_json::Value::Null);
                let payload = if request_path == "/api/$events/result" && event_reply.is_some() {
                    event_reply.unwrap().to_owned()
                } else if request_path == "/api/session/prompt" {
                    serde_json::json!({"type":"server-response","rpcId":rpc_id,"result":{"ok":true,"value":{"accepted":true}}}).to_string()
                } else if request_path == "/api/session/page" && page.is_some() {
                    page.unwrap().to_owned()
                } else {
                    serde_json::json!({"type":"server-response","rpcId":rpc_id,"result":{"ok":true,"value":{}}}).to_string()
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                let _ = stream.write_all(response.as_bytes());
            });
        }
    });
    (port, rx, handle)
}

/// A loopback Gateway mux mock. It validates the upgrade path + `/connect`
/// cookie, records the exact open frame, then plays the scripted captured
/// items. The first channel message is `{path, cookie}` from the handshake;
/// the second is `{open: <open frame>}` from the `$events` open.
// `tungstenite::accept_hdr`'s callback signature returns `ErrorResponse` by value;
// that type is large but is the crate's required API shape.
#[allow(clippy::result_large_err)]
pub(crate) fn mock_mux_host(script: MockMuxScript) -> (u16, Receiver<Value>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock mux host");
    let port = listener.local_addr().expect("mock mux addr").port();
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        let handshake_tx = tx.clone();
        let callback = move |request: &Request,
                             response: Response|
              -> Result<Response, ErrorResponse> {
            let cookie = request
                .headers()
                .get("cookie")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            let path = request.uri().path().to_owned();
            let _ = handshake_tx.send(json!({ "path": path.clone(), "cookie": cookie.clone() }));
            if path != REMOTE_STREAM_MUX_PATH {
                return Err(Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Some("unexpected mux path".into()))
                    .expect("404 response"));
            }
            if script.require_cookie && cookie != PEER_COOKIE {
                return Err(Response::builder()
                    .status(StatusCode::UNAUTHORIZED)
                    .body(Some("connect cookie required".into()))
                    .expect("401 response"));
            }
            Ok(response)
        };
        let Ok(mut socket) = tungstenite::accept_hdr(stream, callback) else {
            return;
        };
        let Ok(tungstenite::Message::Text(open)) = socket.read() else {
            return;
        };
        let Ok(open) = serde_json::from_str::<Value>(open.as_str()) else {
            return;
        };
        let stream_id = open
            .get("streamId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let _ = tx.send(json!({ "open": open }));
        if script.ready {
            let _ = socket.send(tungstenite::Message::text(
                ready_item(&stream_id).to_string(),
            ));
        }
        if script.waterfall {
            let _ = socket.send(tungstenite::Message::text(
                question_item(&stream_id).to_string(),
            ));
        }
        if let Some(event_id) = script.cancel_event_id {
            let _ = socket.send(tungstenite::Message::text(
                json!({
                    "type": "item",
                    "streamId": stream_id,
                    "value": { "type": "cancel", "eventId": event_id },
                })
                .to_string(),
            ));
        }
        if script.stream_error {
            let _ = socket.send(tungstenite::Message::text(
                json!({
                    "type": "error",
                    "streamId": stream_id,
                    "error": { "code": "generation-lost", "message": "event stream lost" },
                })
                .to_string(),
            ));
        }
        // Stay open for the Host lifetime; exit when the adapter closes.
        loop {
            match socket.read() {
                Ok(tungstenite::Message::Close(_)) | Err(_) => return,
                Ok(_) => {}
            }
        }
    });
    (port, rx, handle)
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Wait (bounded) for the next mock event, panicking with `label` on timeout.
pub(crate) fn recv_within<T>(rx: &Receiver<T>, label: &str) -> T {
    match rx.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(value) => value,
        Err(error) => panic!("timed out waiting for {label}: {error}"),
    }
}
