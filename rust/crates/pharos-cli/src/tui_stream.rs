//! Read-only, bounded Super Agent live snapshots. Authoritative messages remain separate.
use std::io::{BufRead, BufReader, Read};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::Duration;
use url::Url;

const MAX_LINE: u64 = 256 * 1024;
const MAX_EVENT: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StreamTarget {
    pub generation: u64,
    pub channel: String,
    pub run: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StreamEvent {
    Partial {
        turn: u64,
        text: String,
    },
    Reset,
    Terminal,
    /// Stream is unavailable or disconnected. Continue ordinary polling.
    Unavailable,
}
#[derive(Clone, Debug)]
pub(crate) struct StreamUpdate {
    pub target: StreamTarget,
    pub event: StreamEvent,
}

/// One worker per active view. Dropping cancels it; a bounded read timeout
/// releases a worker even when the server stops sending heartbeats.
pub(crate) struct Stream {
    cancelled: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<StreamUpdate>>>,
}
impl Stream {
    pub(crate) fn start(
        base: Url,
        origin: Url,
        cookie: String,
        tenant: String,
        target: StreamTarget,
    ) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let latest = Arc::new(Mutex::new(None));
        let stop = cancelled.clone();
        let output = latest.clone();
        thread::spawn(move || {
            let publish = |event| {
                if !stop.load(Ordering::Acquire) {
                    if let Ok(mut slot) = output.lock() {
                        *slot = Some(StreamUpdate {
                            target: target.clone(),
                            event,
                        });
                    }
                }
            };
            let segments = [
                "api",
                "v1",
                "tenants",
                &tenant,
                "channels",
                &target.channel,
                "superagent",
                "runs",
                &target.run,
                "stream",
            ];
            if segments
                .iter()
                .any(|s| s.is_empty() || *s == "." || *s == "..")
            {
                publish(StreamEvent::Unavailable);
                return;
            }
            let result = (|| {
                let url = crate::tenant_commands::endpoint(&base, &segments)?;
                let agent = ureq::AgentBuilder::new()
                    .redirects(0)
                    .timeout(Duration::from_secs(120))
                    .timeout_connect(Duration::from_secs(3))
                    .timeout_read(Duration::from_secs(30))
                    .build();
                let response = crate::tenant_commands::request(
                    &agent,
                    "GET",
                    url,
                    &origin,
                    Some(&cookie),
                    None,
                    None,
                )?;
                if !response
                    .header("content-type")
                    .unwrap_or("")
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("text/event-stream")
                {
                    return Err("Unsupported stream".to_owned());
                }
                consume(
                    BufReader::new(response.into_reader()),
                    &target.run,
                    &stop,
                    &publish,
                )
            })();
            if result.is_err() && !stop.load(Ordering::Acquire) {
                publish(StreamEvent::Unavailable);
            }
        });
        Self { cancelled, latest }
    }
    pub(crate) fn take(&self) -> Option<StreamUpdate> {
        self.latest.lock().ok()?.take()
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

fn consume<R: BufRead>(
    mut reader: R,
    run: &str,
    stop: &AtomicBool,
    publish: &impl Fn(StreamEvent),
) -> Result<(), String> {
    let mut event = String::new();
    let mut data = String::new();
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut line = Vec::new();
        let n = reader
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| "Stream read failed")?;
        if n == 0 {
            return Err("Stream ended".into());
        }
        if n as u64 > MAX_LINE {
            return Err("Stream line too large".into());
        }
        let line = std::str::from_utf8(&line)
            .map_err(|_| "Invalid stream text")?
            .trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if !data.is_empty() {
                if data.ends_with('\n') {
                    data.pop();
                }
                if let Some(update) = parse_event(&event, &data, run)? {
                    let terminal = update == StreamEvent::Terminal;
                    publish(update);
                    if terminal {
                        return Ok(());
                    }
                }
            }
            event.clear();
            data.clear();
        } else if !line.starts_with(':') {
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => event = value.to_owned(),
                "data" => {
                    if data.len().saturating_add(value.len()).saturating_add(1) > MAX_EVENT {
                        return Err("Stream event too large".into());
                    }
                    data.push_str(value);
                    data.push('\n');
                }
                _ => {}
            }
        }
    }
}
fn parse_event(event: &str, data: &str, run: &str) -> Result<Option<StreamEvent>, String> {
    if !matches!(event, "partial" | "reset" | "terminal") {
        return Ok(None);
    }
    let value: serde_json::Value =
        serde_json::from_str(data).map_err(|_| "Invalid stream event")?;
    if value.get("runId").and_then(|v| v.as_str()) != Some(run) {
        return Ok(None);
    }
    match event {
        "partial" => {
            let turn = value
                .get("turn")
                .and_then(|v| v.as_u64())
                .ok_or("Invalid stream turn")?;
            let text = value
                .get("text")
                .and_then(|v| v.as_str())
                .ok_or("Invalid stream text")?;
            Ok(Some(StreamEvent::Partial {
                turn,
                text: text.to_owned(),
            }))
        }
        "reset" => Ok(Some(StreamEvent::Reset)),
        "terminal" => Ok(Some(StreamEvent::Terminal)),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    #[test]
    fn framed_snapshots_and_terminal() {
        let bytes = b": heartbeat\r\nevent: partial\r\ndata: {\"runId\":\"r\",\r\ndata: \"turn\":1,\"text\":\"hello\"}\r\n\r\nevent: terminal\ndata: {\"runId\":\"r\"}\n\n";
        let out = Mutex::new(Vec::new());
        consume(
            BufReader::with_capacity(2, Cursor::new(bytes)),
            "r",
            &AtomicBool::new(false),
            &|e| out.lock().unwrap().push(e),
        )
        .unwrap();
        assert_eq!(
            *out.lock().unwrap(),
            vec![
                StreamEvent::Partial {
                    turn: 1,
                    text: "hello".into()
                },
                StreamEvent::Terminal
            ]
        );
    }
    #[test]
    fn ignores_other_run_and_unknown_event() {
        assert_eq!(
            parse_event(
                "partial",
                r#"{"runId":"other","turn":1,"text":"secret"}"#,
                "r"
            )
            .unwrap(),
            None
        );
        assert_eq!(parse_event("tool", "{}", "r").unwrap(), None);
    }
    #[test]
    fn bounded_and_cancelled() {
        let bytes = vec![b'x'; MAX_LINE as usize + 1];
        assert!(consume(
            BufReader::new(Cursor::new(bytes)),
            "r",
            &AtomicBool::new(false),
            &|_| {}
        )
        .is_err());
        assert!(consume(
            BufReader::new(Cursor::new(b"")),
            "r",
            &AtomicBool::new(true),
            &|_| panic!("cancelled")
        )
        .is_ok());
    }
}
