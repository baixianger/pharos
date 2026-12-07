//! Read-only, bounded Super Agent live snapshots. Authoritative messages remain separate.
use std::io::{BufRead, BufReader, Read};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::thread;
use std::time::Duration;
use url::Url;

const MAX_LINE: u64 = 512 * 1024;
const MAX_EVENT: usize = 512 * 1024;
const MAX_WORKERS: usize = 2;
static WORKERS: WorkerLimit = WorkerLimit(AtomicUsize::new(0));
struct WorkerLimit(AtomicUsize);
struct Permit(&'static WorkerLimit);
impl WorkerLimit {
    fn acquire(&'static self) -> Option<Permit> {
        self.0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_WORKERS).then_some(n + 1)
            })
            .ok()
            .map(|_| Permit(self))
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, Ordering::AcqRel);
    }
}
fn publish(
    latest: &Mutex<Option<StreamUpdate>>,
    cancelled: &AtomicBool,
    target: &StreamTarget,
    event: StreamEvent,
) {
    if let Ok(mut slot) = latest.lock() {
        if !cancelled.load(Ordering::Acquire)
            && !matches!(
                slot.as_ref().map(|u| &u.event),
                Some(StreamEvent::Terminal | StreamEvent::AccessDenied)
            )
        {
            *slot = Some(StreamUpdate {
                target: target.clone(),
                event,
            });
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StreamTarget {
    pub generation: u64,
    pub tenant: String,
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
    AccessDenied,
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
        Self::start_with_limit(base, origin, cookie, tenant, target, &WORKERS)
    }
    fn start_with_limit(
        base: Url,
        origin: Url,
        cookie: String,
        tenant: String,
        target: StreamTarget,
        workers: &'static WorkerLimit,
    ) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let latest = Arc::new(Mutex::new(None));
        let Some(permit) = workers.acquire() else {
            publish(&latest, &cancelled, &target, StreamEvent::Unavailable);
            return Self { cancelled, latest };
        };
        let stop = cancelled.clone();
        let output = latest.clone();
        let spawn_target = target.clone();
        let result = thread::Builder::new()
            .name("pharos-superagent-stream".into())
            .spawn(move || {
                let _permit = permit;
                let target = spawn_target;
                let publish = |event| publish(&output, &stop, &target, event);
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
                if tenant != target.tenant
                    || segments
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
                if let Err(error) = result
                    && !stop.load(Ordering::Acquire)
                {
                    publish(if error == "HTTP 401" || error == "HTTP 403" {
                        StreamEvent::AccessDenied
                    } else {
                        StreamEvent::Unavailable
                    });
                }
            });
        if result.is_err() {
            publish(&latest, &cancelled, &target, StreamEvent::Unavailable);
        }
        Self { cancelled, latest }
    }
    pub(crate) fn take(&self) -> Option<StreamUpdate> {
        self.latest.lock().ok()?.take()
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Ok(mut slot) = self.latest.lock() {
            *slot = None;
        }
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
    fn rapid_switch_caps_workers_and_discards_cancelled_scope() {
        use std::{
            io::Write,
            net::TcpListener,
            sync::{Barrier, mpsc},
            time::Instant,
        };
        static LIMIT: WorkerLimit = WorkerLimit(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let barrier = Arc::new(Barrier::new(3));
        let (ready_tx, ready_rx) = mpsc::channel();
        let accept_barrier = barrier.clone();
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let gate = accept_barrier.clone();
                let ready = ready_tx.clone();
                thread::spawn(move || {
                    let mut reader = BufReader::new(socket.try_clone().unwrap());
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                            break;
                        }
                    }
                    // Both workers are waiting for response headers before cancellation.
                    // This creates an actual blocked read rather than racing the client's
                    // first cancellation check after headers have already arrived.
                    ready.send(()).unwrap();
                    gate.wait();
                    let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\nevent: partial\ndata: {\"runId\":\"r\",\"turn\":1,\"text\":\"old\"}\n\n");
                });
            }
        });
        let target = |generation| StreamTarget {
            generation,
            tenant: "t".into(),
            channel: "c".into(),
            run: "r".into(),
        };
        let first = Stream::start_with_limit(
            base.clone(),
            base.clone(),
            "Bearer test".into(),
            "t".into(),
            target(1),
            &LIMIT,
        );
        let first_slot = first.latest.clone();
        let second = Stream::start_with_limit(
            base.clone(),
            base.clone(),
            "Bearer test".into(),
            "t".into(),
            target(2),
            &LIMIT,
        );
        let second_slot = second.latest.clone();
        ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        drop(first);
        drop(second);
        for generation in 3..103 {
            let next = Stream::start_with_limit(
                base.clone(),
                base.clone(),
                "Bearer test".into(),
                "t".into(),
                target(generation),
                &LIMIT,
            );
            let result = next.take().unwrap();
            assert_eq!(result.target.generation, generation);
            assert_eq!(result.event, StreamEvent::Unavailable);
            assert_eq!(LIMIT.0.load(Ordering::Acquire), 2);
        }
        barrier.wait();
        server.join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while LIMIT.0.load(Ordering::Acquire) != 0 && Instant::now() < deadline {
            thread::yield_now();
        }
        assert_eq!(LIMIT.0.load(Ordering::Acquire), 0);
        assert!(first_slot.lock().unwrap().is_none());
        assert!(second_slot.lock().unwrap().is_none());
    }

    #[test]
    fn terminal_is_not_overwritten_by_disconnect() {
        let slot = Mutex::new(None);
        let cancelled = AtomicBool::new(false);
        let target = StreamTarget {
            generation: 1,
            tenant: "t".into(),
            channel: "c".into(),
            run: "r".into(),
        };
        publish(&slot, &cancelled, &target, StreamEvent::Terminal);
        publish(&slot, &cancelled, &target, StreamEvent::Unavailable);
        assert_eq!(
            slot.lock().unwrap().as_ref().unwrap().event,
            StreamEvent::Terminal
        );
    }

    #[test]
    fn revoked_stream_reports_access_denied_and_keeps_that_signal() {
        use std::{io::Write, net::TcpListener, time::Instant};
        static LIMIT: WorkerLimit = WorkerLimit(AtomicUsize::new(0));
        for status in [401, 403] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
            let server = thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = [0u8; 2048];
                let _ = socket.read(&mut request).unwrap();
                write!(
                    socket,
                    "HTTP/1.1 {status} Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            });
            let target = StreamTarget {
                generation: 1,
                tenant: "t".into(),
                channel: "c".into(),
                run: "r".into(),
            };
            let stream = Stream::start_with_limit(
                base.clone(),
                base,
                "synthetic".into(),
                "t".into(),
                target,
                &LIMIT,
            );
            let deadline = Instant::now() + Duration::from_secs(3);
            let update = loop {
                if let Some(update) = stream.take() {
                    break update;
                }
                assert!(Instant::now() < deadline);
                thread::yield_now();
            };
            assert_eq!(update.event, StreamEvent::AccessDenied);
            server.join().unwrap();
        }
        let slot = Mutex::new(None);
        let cancelled = AtomicBool::new(false);
        let target = StreamTarget {
            generation: 1,
            tenant: "t".into(),
            channel: "c".into(),
            run: "r".into(),
        };
        publish(&slot, &cancelled, &target, StreamEvent::AccessDenied);
        publish(&slot, &cancelled, &target, StreamEvent::Unavailable);
        assert_eq!(
            slot.lock().unwrap().as_ref().unwrap().event,
            StreamEvent::AccessDenied
        );
    }

    #[test]
    fn bounded_and_cancelled() {
        let bytes = vec![b'x'; MAX_LINE as usize + 1];
        assert!(
            consume(
                BufReader::new(Cursor::new(bytes)),
                "r",
                &AtomicBool::new(false),
                &|_| {}
            )
            .is_err()
        );
        assert!(
            consume(
                BufReader::new(Cursor::new(b"")),
                "r",
                &AtomicBool::new(true),
                &|_| panic!("cancelled")
            )
            .is_ok()
        );
    }
}
