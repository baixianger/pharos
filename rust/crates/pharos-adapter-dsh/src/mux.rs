//! Blocking client for the dsh Gateway mux WebSocket (`/api/remote.mux`).
//!
//! The Gateway forwards application-selected Cordis events (the ones HITL turns
//! into cards: `user-questions/request`, `approval/request`) over a Remote
//! stream whose first item is the **authoritative** generation id:
//!
//! ```text
//! -> {"type":"open","streamId":"<uuid>","endpoint":"$events","payload":{"args":{}}}
//! <- {"type":"item","streamId":"<uuid>","value":{"type":"ready","clientId":"…","host":{"home":"…"}}}
//! <- {"type":"item","streamId":"<uuid>","value":{"type":"waterfall","event":"user-questions/request",
//!      "eventId":"…","agentId":"session-…","request":{…}}}
//! ```
//!
//! The socket is opened with the *same* `/connect` cookie as the HTTP
//! transport (same Peer/generation); answers still travel over the HTTP
//! `$events/result` RPC and must carry this `clientId`. Captures:
//! `/workspace/pharos/2026-11-12_dsh-real/logs/dsh-web-ws.jsonl` (line 4 is the
//! `$events` open; the ready item follows immediately).
//!
//! The reader runs in a background thread because `DshHttpTransport` is blocking. It polls the socket with a short read timeout so it can observe
//! shutdown while still replying to server Ping control frames (tungstenite
//! queues and flushes Pongs automatically on the next read).

use pharos_agent_session::AdapterError;
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tungstenite::client::ClientRequestBuilder;
use tungstenite::http::Uri;
use tungstenite::{Message, WebSocket};
use uuid::Uuid;

/// Exact Gateway WebSocket route (`REMOTE_STREAM_MUX_PATH`).
pub const REMOTE_STREAM_MUX_PATH: &str = "/api/remote.mux";
/// Gateway-internal logical stream carrying the forwarded Cordis events.
pub const REMOTE_EVENT_STREAM_ENDPOINT: &str = "$events";

const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Short read poll so the reader can see a shutdown request; server heartbeats
/// are WebSocket Ping control frames, which tungstenite answers on the next
/// read/flush, so this is not a liveness interval.
const READ_POLL_INTERVAL: Duration = Duration::from_millis(200);

/// One item observed on the Gateway mux `$events` stream.
#[derive(Debug, Clone)]
pub enum MuxEvent {
    /// The Host's generation id (`$events` ready frame). Bind it; never invent.
    Ready { client_id: String },
    /// A forwarded Cordis waterfall (`user-questions/request`,
    /// `approval/request`, …), kept verbatim so the HITL parser can read the
    /// real `eventId`/`agentId`/`request` fields.
    Waterfall { value: Value },
    /// The Host withdrew a pending interaction; never answer it.
    Cancel { event_id: String },
    /// Mux/stream error: drop the bound generation and surface explicitly.
    StreamError { message: String },
    /// The `$events` stream ended: a new generation needs a new ready frame.
    StreamEnd,
    /// The socket is gone; the adapter clears the generation binding.
    Closed { message: String },
}

/// The exact captured `$events` open frame (real capture line 4 of both jsonl
/// files): `{"type":"open","streamId":uuid,"endpoint":"$events","payload":{"args":{}}}`.
pub fn open_frame(stream_id: &str) -> Value {
    json!({
        "type": "open",
        "streamId": stream_id,
        "endpoint": REMOTE_EVENT_STREAM_ENDPOINT,
        "payload": { "args": {} },
    })
}

/// Parse one server text frame from the mux.
///
/// Returns `None` for frames that are not session-relevant (chunks,
/// snapshots) and for items belonging to a different stream. `emit` and
/// journal-shaped `event` items are forwarded so todo/goal activity is not
/// dropped. A `ready` frame
/// without a non-empty `clientId` yields `None` — the adapter never invents an
/// id.
pub fn classify_mux_message(raw: &str, stream_id: &str) -> Option<MuxEvent> {
    let message: Value = serde_json::from_str(raw).ok()?;
    let on_our_stream = message
        .get("streamId")
        .and_then(Value::as_str)
        .map(|id| id == stream_id)
        .unwrap_or(true);
    match message.get("type").and_then(Value::as_str)? {
        "item" => {
            if !on_our_stream {
                return None;
            }
            let value = message.get("value")?;
            match value.get("type").and_then(Value::as_str)? {
                "ready" => value
                    .get("clientId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                    .map(|id| MuxEvent::Ready {
                        client_id: id.to_owned(),
                    }),
                "waterfall" => Some(MuxEvent::Waterfall {
                    value: value.clone(),
                }),
                // Journal-shaped activity (`todo/write`, `goal/change`) and
                // `emit` (`goal/activation-changed`) used to be dropped here,
                // so the live suite could never bless todo/goal from `$events`.
                "event" | "emit" => Some(MuxEvent::Waterfall {
                    value: value.clone(),
                }),
                "cancel" => event_id(value).map(|event_id| MuxEvent::Cancel { event_id }),
                "error" => Some(MuxEvent::StreamError {
                    message: error_message(value),
                }),
                "end" => Some(MuxEvent::StreamEnd),
                // Other forwarded types (keep-alives, etc.) stay ignored.
                _ => None,
            }
        }
        "cancel" => {
            if let Some(event_id) = event_id(&message) {
                Some(MuxEvent::Cancel { event_id })
            } else if message.get("streamId").and_then(Value::as_str) == Some(stream_id) {
                // A mux-level cancel without an eventId cancels the stream
                // itself; the generation is gone, so drop it like an `end`.
                Some(MuxEvent::StreamEnd)
            } else {
                None
            }
        }
        "error" => on_our_stream.then(|| MuxEvent::StreamError {
            message: error_message(&message),
        }),
        "end" => on_our_stream.then_some(MuxEvent::StreamEnd),
        _ => None,
    }
}

fn event_id(value: &Value) -> Option<String> {
    for pointer in ["/eventId", "/value/eventId"] {
        if let Some(id) = value
            .pointer(pointer)
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
        {
            return Some(id.to_owned());
        }
    }
    None
}

fn error_message(value: &Value) -> String {
    if let Some(message) = value
        .pointer("/error/message")
        .or_else(|| value.pointer("/value/error/message"))
        .and_then(Value::as_str)
        .filter(|message| !message.trim().is_empty())
    {
        return message.to_owned();
    }
    if let Some(error) = value
        .pointer("/error")
        .or_else(|| value.pointer("/value/error"))
    {
        return match error {
            Value::String(message) => message.clone(),
            other => other.to_string(),
        };
    }
    "dsh $events mux error".to_owned()
}

/// Live `$events` socket. Dropping it closes the socket and joins the reader.
///
/// The adapter keeps one instance for the Host lifetime; the binding it yields
/// is only valid for that generation (a reconnect needs a fresh `ready`).
pub struct DshEventMux {
    events: Receiver<MuxEvent>,
    shutdown: Sender<()>,
    reader: Option<JoinHandle<()>>,
    stream_id: String,
}

impl std::fmt::Debug for DshEventMux {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DshEventMux")
            .field("stream_id", &self.stream_id)
            .finish_non_exhaustive()
    }
}

impl DshEventMux {
    /// Open `/api/remote.mux` with the `/connect` cookie, then open `$events`.
    ///
    /// The cookie must come from the same Peer/generation as the HTTP
    /// transport; callers pass the string obtained from `ensure_cookie`.
    pub fn connect(port: u16, cookie: &str) -> Result<Self, AdapterError> {
        let url = format!("ws://127.0.0.1:{port}{REMOTE_STREAM_MUX_PATH}");
        let uri: Uri = url
            .parse()
            .map_err(|error| AdapterError::new(format!("dsh $events mux url: {error}")))?;
        let request = ClientRequestBuilder::new(uri)
            .with_header("Cookie", cookie)
            // Same origin a browser on the loopback page presents to the Gateway.
            .with_header("Origin", format!("http://127.0.0.1:{port}"));
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream = TcpStream::connect_timeout(&address, OPEN_TIMEOUT).map_err(|error| {
            AdapterError::new(format!(
                "dsh $events mux connect to 127.0.0.1:{port} failed: {error}"
            ))
        })?;
        let _ = stream.set_nodelay(true);
        stream
            .set_read_timeout(Some(HANDSHAKE_TIMEOUT))
            .map_err(|error| AdapterError::new(format!("dsh $events mux timeout: {error}")))?;
        stream
            .set_write_timeout(Some(HANDSHAKE_TIMEOUT))
            .map_err(|error| AdapterError::new(format!("dsh $events mux timeout: {error}")))?;

        let (mut socket, _response) = tungstenite::client(request, stream).map_err(|error| {
            AdapterError::new(format!("dsh $events mux handshake failed: {error}"))
        })?;
        // From here on the reader polls with a short timeout so `close()` can
        // shut it down promptly; tungstenite keeps partial-frame state across
        // `WouldBlock`, so the socket stays framed correctly.
        socket
            .get_ref()
            .set_read_timeout(Some(READ_POLL_INTERVAL))
            .map_err(|error| AdapterError::new(format!("dsh $events mux timeout: {error}")))?;

        let stream_id = Uuid::new_v4().to_string();
        socket
            .send(Message::text(open_frame(&stream_id).to_string()))
            .map_err(|error| AdapterError::new(format!("dsh $events mux open failed: {error}")))?;

        let (event_tx, event_rx) = mpsc::channel();
        let (shutdown_tx, shutdown_rx) = mpsc::channel();
        let reader_stream_id = stream_id.clone();
        let reader = thread::spawn(move || {
            read_loop(socket, &reader_stream_id, event_tx, shutdown_rx);
        });

        Ok(Self {
            events: event_rx,
            shutdown: shutdown_tx,
            reader: Some(reader),
            stream_id,
        })
    }

    /// The `$events` stream id this socket opened (one generation).
    pub fn stream_id(&self) -> &str {
        &self.stream_id
    }

    /// Drain every item observed since the last call (never blocks).
    pub fn try_events(&self) -> Vec<MuxEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            events.push(event);
        }
        events
    }

    /// Close the socket and join the reader thread (at most one poll interval).
    pub fn close(&mut self) {
        let _ = self.shutdown.send(());
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for DshEventMux {
    fn drop(&mut self) {
        self.close();
    }
}

fn read_loop(
    mut socket: WebSocket<TcpStream>,
    stream_id: &str,
    events: Sender<MuxEvent>,
    shutdown: Receiver<()>,
) {
    loop {
        if shutdown.try_recv().is_ok() {
            let _ = socket.close(None);
            let _ = socket.flush();
            return;
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                if let Some(event) = classify_mux_message(text.as_str(), stream_id)
                    && events.send(event).is_err()
                {
                    return;
                }
            }
            Ok(Message::Close(frame)) => {
                let message = frame
                    .map(|frame| frame.reason.to_string())
                    .filter(|reason| !reason.is_empty())
                    .unwrap_or_else(|| "dsh $events mux closed by the Host".to_owned());
                let _ = events.send(MuxEvent::Closed { message });
                return;
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(
                error @ (tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed),
            ) => {
                let _ = events.send(MuxEvent::Closed {
                    message: format!("dsh $events mux closed: {error}"),
                });
                return;
            }
            Err(error) => {
                let _ = events.send(MuxEvent::Closed {
                    message: format!("dsh $events mux read failed: {error}"),
                });
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_frame_matches_the_captured_gateway_shape() {
        let frame = open_frame("ebedfca6-41a3-41cc-8e1f-545822d2befc");
        assert_eq!(frame["type"], "open");
        assert_eq!(frame["streamId"], "ebedfca6-41a3-41cc-8e1f-545822d2befc");
        assert_eq!(frame["endpoint"], "$events");
        assert_eq!(frame["payload"], json!({"args": {}}));
    }

    #[test]
    fn captured_ready_item_yields_the_client_id() {
        let raw = r#"{"type":"item","streamId":"ebedfca6-41a3-41cc-8e1f-545822d2befc","value":{"type":"ready","clientId":"e23be0e3-97ba-49cb-81d8-0c6c7b05edc0","host":{"home":"/home/box"}}}"#;
        match classify_mux_message(raw, "ebedfca6-41a3-41cc-8e1f-545822d2befc") {
            Some(MuxEvent::Ready { client_id }) => {
                assert_eq!(client_id, "e23be0e3-97ba-49cb-81d8-0c6c7b05edc0");
            }
            other => panic!("expected ready, got {other:?}"),
        }
        // A ready frame without an id never produces an invented binding.
        let no_id = r#"{"type":"item","streamId":"s","value":{"type":"ready","host":{}}}"#;
        assert!(classify_mux_message(no_id, "s").is_none());
    }

    #[test]
    fn captured_waterfall_item_is_kept_verbatim() {
        let raw = r#"{"type":"item","streamId":"ebedfca6","value":{"type":"waterfall","event":"user-questions/request","eventId":"79e47121-02b6-4988-88a0-e61cc7a76379","agentId":"session-a00e0d8d-2153-47fb-9501-6874726ce02c","request":{"questions":[{"id":"env","question":"Which environment?"}]}}}"#;
        match classify_mux_message(raw, "ebedfca6") {
            Some(MuxEvent::Waterfall { value }) => {
                assert_eq!(value["event"], "user-questions/request");
                assert_eq!(value["eventId"], "79e47121-02b6-4988-88a0-e61cc7a76379");
                assert_eq!(
                    value["agentId"],
                    "session-a00e0d8d-2153-47fb-9501-6874726ce02c"
                );
                assert_eq!(value["request"]["questions"][0]["id"], "env");
            }
            other => panic!("expected waterfall, got {other:?}"),
        }
    }

    #[test]
    fn cancel_and_error_and_end_frames_are_classified() {
        let item_cancel =
            r#"{"type":"item","streamId":"s","value":{"type":"cancel","eventId":"e-cancel-1"}}"#;
        match classify_mux_message(item_cancel, "s") {
            Some(MuxEvent::Cancel { event_id }) => assert_eq!(event_id, "e-cancel-1"),
            other => panic!("expected cancel, got {other:?}"),
        }
        let mux_cancel = r#"{"type":"cancel","streamId":"s","eventId":"e-cancel-2"}"#;
        match classify_mux_message(mux_cancel, "s") {
            Some(MuxEvent::Cancel { event_id }) => assert_eq!(event_id, "e-cancel-2"),
            other => panic!("expected mux cancel, got {other:?}"),
        }
        let error = r#"{"type":"error","streamId":"s","error":{"code":"gone","message":"event stream lost"}}"#;
        match classify_mux_message(error, "s") {
            Some(MuxEvent::StreamError { message }) => assert_eq!(message, "event stream lost"),
            other => panic!("expected stream error, got {other:?}"),
        }
        let end = r#"{"type":"end","streamId":"s"}"#;
        assert!(matches!(
            classify_mux_message(end, "s"),
            Some(MuxEvent::StreamEnd)
        ));
    }

    #[test]
    fn foreign_streams_are_ignored_but_event_and_emit_are_forwarded() {
        let other_stream =
            r#"{"type":"item","streamId":"other","value":{"type":"ready","clientId":"nope"}}"#;
        assert!(classify_mux_message(other_stream, "ours").is_none());
        let emit = r#"{"type":"item","streamId":"ours","value":{"type":"emit","event":"goal/activation-changed"}}"#;
        assert!(matches!(
            classify_mux_message(emit, "ours"),
            Some(MuxEvent::Waterfall { .. })
        ));
        let todo = r#"{"type":"item","streamId":"ours","value":{"type":"event","event":{"type":"todo/write","data":{"todos":[]}}}}"#;
        assert!(matches!(
            classify_mux_message(todo, "ours"),
            Some(MuxEvent::Waterfall { .. })
        ));
        assert!(classify_mux_message("not json", "ours").is_none());
    }
}
