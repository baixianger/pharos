//! Dedicated PG fixture and test-only loopback adapter around the real worker.
//! This is not the production Host router and requires a pinned isolated CLI.
use super::store::{Actor, CheckedTenant, WorkerScope};
use crate::{identity::PgIdentityStore, nodes::PgNodeStore, TenantId};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use better_auth::seaorm::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};
use ed25519_dalek::{Signer, SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tracing::instrument::WithSubscriber;

struct FixtureDispatchModel {
    thread: String,
    node: String,
}
impl crate::superagent::ModelPort for FixtureDispatchModel {
    fn turn(
        &mut self,
        _: &crate::superagent::Scope,
        _: &[String],
    ) -> Result<crate::superagent::Turn, String> {
        use rig_core::completion::message::{AssistantContent, AssistantMessage};
        crate::superagent::rig_adapter::completed_turn(AssistantMessage::new(vec![
            AssistantContent::tool_call(
                "fixture-call",
                "dispatch_task".try_into().map_err(|_| "name".to_owned())?,
                json!({"threadId":self.thread,"nodeId":self.node,"grantId":"fullchain-grant","revision":1}),
            ),
        ]))
    }
}

struct DeadlineModel {
    started: Option<tokio::sync::oneshot::Sender<()>>,
    release: std::sync::mpsc::Receiver<()>,
    calls: Arc<AtomicUsize>,
}
impl crate::superagent::ModelPort for DeadlineModel {
    fn turn(
        &mut self,
        _: &crate::superagent::Scope,
        _: &[String],
    ) -> Result<crate::superagent::Turn, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(started) = self.started.take() {
            let _ = started.send(());
        }
        self.release.recv().map_err(|_| "fixture".to_owned())?;
        use rig_core::completion::message::{AssistantContent, AssistantMessage};
        crate::superagent::rig_adapter::completed_turn(AssistantMessage::new(vec![
            AssistantContent::text("late synthetic response"),
        ]))
    }
}
struct FixtureFinalModel;
impl crate::superagent::ModelPort for FixtureFinalModel {
    fn turn(
        &mut self,
        _: &crate::superagent::Scope,
        history: &[String],
    ) -> Result<crate::superagent::Turn, String> {
        if history.len() != 3 || !history[2].contains("operationId") {
            return Err("missing tool result".into());
        }
        use rig_core::completion::message::{AssistantContent, AssistantMessage};
        crate::superagent::rig_adapter::completed_turn(AssistantMessage::new(vec![
            AssistantContent::text("synthetic completion"),
        ]))
    }
}
#[derive(Clone)]
struct Bridge {
    identity: PgIdentityStore,
    nodes: PgNodeStore,
    tenant: TenantId,
    node: String,
    owner_token: String,
    expected_op: String,
    origin: String,
    effect_file: PathBuf,
    effects: Arc<AtomicUsize>,
    guard: Arc<super::receipt_trace::Guard>,
    saved_command: Arc<Mutex<Option<Value>>>,
    inject_changed: Arc<AtomicBool>,
    changed_delivered: Arc<AtomicUsize>,
    changed_identity_valid: Arc<AtomicBool>,
    lose: bool,
}
async fn scope(s: &Bridge, h: &HeaderMap) -> Result<WorkerScope, StatusCode> {
    async {
        if h.get(axum::http::header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            != Some(s.origin.as_str())
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let bearer = h
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|x| x.to_str().ok())
            .and_then(|x| x.strip_prefix("Bearer "))
            .ok_or(StatusCode::UNAUTHORIZED)?;
        let proof = s
            .nodes
            .credential_proof(bearer)
            .await
            .map_err(|_| StatusCode::FORBIDDEN)?;
        WorkerScope::open(&s.identity, &s.tenant, proof)
            .await
            .map_err(|_| StatusCode::FORBIDDEN)
    }
    .with_subscriber(s.guard.subscriber())
    .await
}
async fn status(State(s): State<Bridge>, Path(tenant): Path<String>, h: HeaderMap) -> Response {
    if tenant != s.tenant.as_str() || scope(&s, &h).await.is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    Json(json!({"nodeId":s.node})).into_response()
}
async fn publish(
    State(s): State<Bridge>,
    Path((tenant, id)): Path<(String, String)>,
    h: HeaderMap,
    Json(v): Json<Value>,
) -> Response {
    if tenant != s.tenant.as_str() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(w) = scope(&s, &h).await else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if v["allowedOperations"] != json!(["session.send"]) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some((ch, session, expires, revision, enabled)) = v["channelId"]
        .as_str()
        .zip(v["sessionRef"].as_str())
        .zip(v["expiresAt"].as_i64())
        .zip(v["revision"].as_i64())
        .zip(v["enabled"].as_bool())
        .map(|((((a, b), c), d), e)| (a, b, c, d, e))
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match w
        .publish_grant(
            ch,
            &id,
            session,
            v["projectRef"].as_str(),
            expires,
            revision,
            enabled,
        )
        .with_subscriber(s.guard.subscriber())
        .await
    {
        Ok(()) => Json(json!({"ok":true})).into_response(),
        Err(_) => StatusCode::CONFLICT.into_response(),
    }
}
async fn claim(State(s): State<Bridge>, Path(tenant): Path<String>, h: HeaderMap) -> Response {
    if tenant != s.tenant.as_str() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(w) = scope(&s, &h).await else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if s.inject_changed.load(Ordering::SeqCst) {
        let Ok(saved) = s.saved_command.lock() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let Some(mut command) = saved.clone() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let original = command.clone();
        if original["operationId"].as_str() != Some(s.expected_op.as_str())
            || original["attemptId"] != original["operationId"]
            || original["objective"] != "objective"
        {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        command["objective"] = json!("changed objective");
        let mut restored = command.clone();
        restored["objective"] = original["objective"].clone();
        if restored != original {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        s.changed_identity_valid.store(true, Ordering::SeqCst);
        s.changed_delivered.fetch_add(1, Ordering::SeqCst);
        return Json(json!({"command":command})).into_response();
    }
    match w.claim().with_subscriber(s.guard.subscriber()).await {
        Ok(None) => Json(json!({"command":null})).into_response(),
        Ok(Some(c)) => {
            let command = json!({"operationId":c.operation_id,"attemptId":c.operation_id,"channelId":c.channel_id,"threadId":c.thread_id,"nodeId":s.node,"grantId":c.grant_id,"grantRevision":c.grant_revision,"sessionRef":c.session_ref,"projectRef":c.project_ref,"leaseEpoch":c.lease_epoch,"leaseExpiresAt":c.lease_expires,"operation":"session.send","objective":c.objective});
            let Ok(mut saved) = s.saved_command.lock() else {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            };
            *saved = Some(command.clone());
            Json(json!({"command":command})).into_response()
        }
        Err(_) => StatusCode::CONFLICT.into_response(),
    }
}
async fn receipt(
    State(s): State<Bridge>,
    Path((tenant, op)): Path<(String, String)>,
    h: HeaderMap,
    Json(v): Json<Value>,
) -> Response {
    if tenant != s.tenant.as_str() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(w) = scope(&s, &h).await else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Some((attempt, epoch, kind)) = v["attemptId"]
        .as_str()
        .zip(v["leaseEpoch"].as_i64())
        .zip(v["kind"].as_str())
        .map(|((a, b), c)| (a, b, c))
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if attempt != op {
        return StatusCode::CONFLICT.into_response();
    }
    match w
        .receipt(&op, epoch, kind, v["result"].as_str())
        .with_subscriber(s.guard.subscriber())
        .await
    {
        Ok(expiry) => Json(json!({"ok":true,"leaseExpiresAt":expiry})).into_response(),
        Err(_) => StatusCode::CONFLICT.into_response(),
    }
}
async fn cancel_control(
    State(s): State<Bridge>,
    Path((tenant, _op)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    if tenant != s.tenant.as_str() || scope(&s, &h).await.is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    Json(json!({"cancelRevision":null})).into_response()
}
async fn owner_effect(State(s): State<Bridge>, h: HeaderMap, Json(v): Json<Value>) -> Response {
    if h.get(axum::http::header::AUTHORIZATION)
        .and_then(|x| x.to_str().ok())
        != Some(s.owner_token.as_str())
        || v["requestId"].as_str() != Some(s.expected_op.as_str())
        || v["text"] != "objective"
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(mut effect) = std::fs::OpenOptions::new()
        .append(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&s.effect_file)
    else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if writeln!(effect, "{}", s.expected_op)
        .and_then(|_| effect.sync_all())
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    s.effects.fetch_add(1, Ordering::SeqCst);
    if s.lose {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    Json(json!({"sessionId":"session-1","status":"completed","assistantText":["synthetic result"]}))
        .into_response()
}
// Isolated synthetic Owner: strictly parse a complete POST, durably record
// the effect, then send zero HTTP bytes and close the exact accepted socket.
fn owner_read(
    stream: &mut std::net::TcpStream,
    buf: &mut [u8],
    stop: &AtomicBool,
    deadline: std::time::Instant,
) -> Result<usize, ()> {
    loop {
        if stop.load(Ordering::SeqCst) || std::time::Instant::now() >= deadline {
            return Err(());
        }
        match stream.read(buf) {
            Ok(n) => {
                return if std::time::Instant::now() < deadline && !stop.load(Ordering::SeqCst) {
                    Ok(n)
                } else {
                    Err(())
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue
            }
            Err(_) => return Err(()),
        }
    }
}
// A timed-out owner thread remains owned here until process exit; it is never
// mistaken for a joined thread or a successful cleanup.
struct DroppingOwner {
    base: String,
    stop: Arc<AtomicBool>,
    closed: Arc<AtomicUsize>,
    task: Option<std::thread::JoinHandle<Result<(), ()>>>,
}
impl DroppingOwner {
    fn start(
        effect_file: PathBuf,
        expected: String,
        effects: Arc<AtomicUsize>,
    ) -> Result<Self, ()> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|_| ())?;
        listener.set_nonblocking(true).map_err(|_| ())?;
        let base = format!("http://{}/", listener.local_addr().map_err(|_| ())?);
        let stop = Arc::new(AtomicBool::new(false));
        let closed = Arc::new(AtomicUsize::new(0));
        let flag = stop.clone();
        let marker = closed.clone();
        let task = std::thread::spawn(move || -> Result<(), ()> {
            while !flag.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(_) => return Err(()),
                };
                stream
                    .set_read_timeout(Some(Duration::from_millis(200)))
                    .map_err(|_| ())?;
                let deadline = std::time::Instant::now() + Duration::from_secs(8);
                let mut bytes = Vec::new();
                let mut buf = [0u8; 4096];
                let (end, len) = loop {
                    let n = owner_read(&mut stream, &mut buf, &flag, deadline)?;
                    if n == 0 {
                        return Err(());
                    }
                    bytes.extend_from_slice(&buf[..n]);
                    if bytes.len() > 65536 {
                        return Err(());
                    }
                    if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = std::str::from_utf8(&bytes[..i]).map_err(|_| ())?;
                        let mut lines = header.split("\r\n");
                        if lines.next() != Some("POST /api/v1/sessions/session-1/messages HTTP/1.1")
                        {
                            return Err(());
                        }
                        let mut lengths = Vec::new();
                        let mut auth = 0;
                        for line in lines {
                            let (name, value) = line.split_once(':').ok_or(())?;
                            if name.eq_ignore_ascii_case("content-length") {
                                lengths.push(value.trim().parse::<usize>().map_err(|_| ())?)
                            }
                            if name.eq_ignore_ascii_case("authorization")
                                && value.trim() == "Bearer SYNTHETIC_OWNER_TOKEN"
                            {
                                auth += 1
                            }
                        }
                        if lengths.len() != 1 || lengths[0] > 32768 || auth != 1 {
                            return Err(());
                        }
                        break (i + 4, lengths[0]);
                    }
                };
                while bytes.len() < end + len {
                    let n = owner_read(&mut stream, &mut buf, &flag, deadline)?;
                    if n == 0 {
                        return Err(());
                    }
                    bytes.extend_from_slice(&buf[..n]);
                    if bytes.len() > 65536 {
                        return Err(());
                    }
                }
                if bytes.len() != end + len {
                    return Err(());
                }
                let body: Value = serde_json::from_slice(&bytes[end..]).map_err(|_| ())?;
                if body["requestId"].as_str() != Some(expected.as_str())
                    || body["text"] != "objective"
                    || flag.load(Ordering::SeqCst)
                    || std::time::Instant::now() >= deadline
                {
                    return Err(());
                }
                let mut file = std::fs::OpenOptions::new()
                    .append(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(&effect_file)
                    .map_err(|_| ())?;
                writeln!(file, "{}", expected)
                    .and_then(|_| file.sync_all())
                    .map_err(|_| ())?;
                effects.fetch_add(1, Ordering::SeqCst);
                stream.shutdown(std::net::Shutdown::Write).map_err(|_| ())?;
                drop(stream);
                marker.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        });
        Ok(Self {
            base,
            stop,
            closed,
            task: Some(task),
        })
    }
    fn stop(&mut self) -> Result<(), ()> {
        self.stop.store(true, Ordering::SeqCst);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !self.task.as_ref().ok_or(())?.is_finished() {
            if std::time::Instant::now() >= deadline {
                return Err(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.task.take().ok_or(())?.join().map_err(|_| ())?
    }
}
impl Drop for DroppingOwner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // The explicit stop path reports thread errors. On early failure, retain
        // ownership and wait for the original thread instead of detaching it.
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}
struct CatchFixture<F: std::future::Future>(Option<std::pin::Pin<Box<F>>>);
impl<F: std::future::Future> CatchFixture<F> {
    fn new(f: F) -> Self {
        Self(Some(Box::pin(f)))
    }
}
impl<F: std::future::Future> std::future::Future for CatchFixture<F> {
    type Output = Result<F::Output, ()>;
    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.0
                .as_mut()
                .expect("poll after completion")
                .as_mut()
                .poll(cx)
        }));
        match polled {
            Ok(std::task::Poll::Ready(v)) => {
                self.0.take();
                std::task::Poll::Ready(Ok(v))
            }
            Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
            Err(_) => {
                self.0.take();
                std::task::Poll::Ready(Err(()))
            }
        }
    }
}
struct Server(
    Option<tokio::sync::oneshot::Sender<()>>,
    Option<tokio::task::JoinHandle<Result<(), std::io::Error>>>,
);
impl Server {
    async fn stop(&mut self) -> Result<(), ()> {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
        // Keep ownership in self across every cancellable await. Only consume
        // the handle once polling has observed its actual terminal outcome.
        let joined =
            match tokio::time::timeout(Duration::from_secs(10), self.1.as_mut().ok_or(())?).await {
                Ok(result) => result,
                Err(_) => {
                    let _ = self.1.as_mut().ok_or(())?.await;
                    self.1.take();
                    return Err(());
                }
            };
        self.1.take();
        match joined {
            Ok(Ok(())) => Ok(()),
            _ => Err(()),
        }
    }
}
static SERVER_DRAIN_FAILED: AtomicBool = AtomicBool::new(false);
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.1.take() {
            // The test owns a multi-thread runtime until this synchronous guard returns.
            // Retain and await the actual task even during unwind/cancellation.
            let ok = tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current()
                    .block_on(async { matches!(task.await, Ok(Ok(()))) })
            });
            if !ok {
                SERVER_DRAIN_FAILED.store(true, Ordering::SeqCst);
            }
        }
    }
}
#[test]
fn cancelled_server_stop_still_drains_original_task() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (release, barrier) = tokio::sync::oneshot::channel();
        let finished = Arc::new(AtomicBool::new(false));
        let marker = finished.clone();
        let task = tokio::spawn(async move {
            let _ = rx.await;
            let _ = barrier.await;
            marker.store(true, Ordering::SeqCst);
            Ok::<(), std::io::Error>(())
        });
        let mut server = Server(Some(tx), Some(task));
        assert!(
            tokio::time::timeout(Duration::from_millis(10), server.stop())
                .await
                .is_err()
        );
        assert!(!finished.load(Ordering::SeqCst));
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            let _ = release.send(());
        });
        drop(server);
        releaser.join().unwrap();
        assert!(finished.load(Ordering::SeqCst));
        assert!(!SERVER_DRAIN_FAILED.load(Ordering::SeqCst));
    });
    drop(rt);
}
#[test]
fn server_drop_waits_for_original_task() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let finished = Arc::new(AtomicBool::new(false));
        let marker = finished.clone();
        let task = tokio::spawn(async move {
            let _ = rx.await;
            marker.store(true, Ordering::SeqCst);
            Ok::<(), std::io::Error>(())
        });
        let server = Server(Some(tx), Some(task));
        drop(server);
        assert!(finished.load(Ordering::SeqCst));
        assert!(!SERVER_DRAIN_FAILED.load(Ordering::SeqCst));
    });
    drop(rt);
}
// Drop never releases a live child. If status cannot be observed, retain the
// original handle and wait rather than claiming a clean fixture shutdown.
struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        match self.0.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => {
                let _ = self.0.kill();
            }
            Err(_) => {}
        }
        loop {
            match self.0.wait() {
                Ok(_) => return,
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}
fn private(path: &std::path::Path, value: &[u8]) -> Result<(), ()> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| ())?;
    f.write_all(value)
        .and_then(|_| f.sync_all())
        .map_err(|_| ())
}
// Optional private, create-only test evidence: no credentials or journal bytes leave this process.
fn export_evidence(
    dir: &std::path::Path,
    mode: &str,
    op: &str,
    epoch: i64,
    binary_hash: &[u8],
    effect: &std::path::Path,
    journal: &std::path::Path,
    cli: &[Option<i32>],
) -> Result<(), ()> {
    use sha2::Digest;
    use std::os::fd::{AsRawFd, FromRawFd};
    if !dir.is_absolute() || !matches!(mode, "normal" | "loss") || epoch != 1 {
        return Err(());
    }
    let held = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(dir)
        .map_err(|_| ())?;
    let meta = held.metadata().map_err(|_| ())?;
    if !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.permissions().mode() & 0o777 != 0o700
    {
        return Err(());
    }
    let effect_bytes = std::fs::read(effect).map_err(|_| ())?;
    if effect_bytes != format!("{op}\n").as_bytes() {
        return Err(());
    }
    let jp = journal.join(format!("{op}.json"));
    let mut jf = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(jp)
        .map_err(|_| ())?;
    let jm = jf.metadata().map_err(|_| ())?;
    if !jm.is_file()
        || jm.uid() != unsafe { libc::geteuid() }
        || jm.permissions().mode() & 0o777 != 0o600
        || jm.len() > 65536
    {
        return Err(());
    }
    let mut journal_bytes = Vec::new();
    Read::by_ref(&mut jf)
        .take(65537)
        .read_to_end(&mut journal_bytes)
        .map_err(|_| ())?;
    if journal_bytes.len() > 65536 {
        return Err(());
    }
    let j: Value = serde_json::from_slice(&journal_bytes).map_err(|_| ())?;
    if j["command"]["operationId"] != op
        || j["command"]["leaseEpoch"] != epoch
        || j["state"]
            != if mode == "normal" {
                "done"
            } else {
                "done_uncertain"
            }
    {
        return Err(());
    }
    let body = json!({"mode":mode,"operationId":op,"leaseEpoch":epoch,"effectCount":1,"effectSha256":format!("{:x}",sha2::Sha256::digest(&effect_bytes)),"journalSha256":format!("{:x}",sha2::Sha256::digest(&journal_bytes)),"journalState":j["state"],"cliExitCodes":cli,"cliSha256":hex::encode(binary_hash)});
    let name = std::ffi::CString::new(format!("worker-{mode}.json")).map_err(|_| ())?;
    let fd = unsafe {
        libc::openat(
            held.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW,
            0o600,
        )
    };
    if fd < 0 {
        return Err(());
    }
    let mut out = unsafe { std::fs::File::from_raw_fd(fd) };
    let bytes = serde_json::to_vec(&body).map_err(|_| ())?;
    out.write_all(&bytes)
        .and_then(|_| out.sync_all())
        .and_then(|_| held.sync_all())
        .map_err(|_| ())
}
async fn canonical(
    db: &better_auth::seaorm::sea_orm::DatabaseConnection,
    tenant: &str,
) -> Result<String, ()> {
    let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT jsonb_build_object('tasks',(SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)::text),'[]'::jsonb) FROM pharos_business.tasks x WHERE tenant_id=$1),'attempts',(SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)::text),'[]'::jsonb) FROM pharos_business.worker_attempts x WHERE tenant_id=$1),'reviews',(SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)::text),'[]'::jsonb) FROM pharos_business.worker_reviews x WHERE tenant_id=$1),'receipts',(SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)::text),'[]'::jsonb) FROM pharos_business.receipts x WHERE tenant_id=$1),'outbox',(SELECT COALESCE(jsonb_agg(to_jsonb(x) ORDER BY to_jsonb(x)::text),'[]'::jsonb) FROM pharos_business.outbox x WHERE tenant_id=$1))::text AS snapshot",vec![tenant.into()])).await.map_err(|_|())?.ok_or(())?;
    row.try_get("", "snapshot").map_err(|_| ())
}
fn executable_pin(path: &std::path::Path) -> Result<(u64, u64, Vec<u8>), ()> {
    use sha2::Digest;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| ())?;
    let meta = file.metadata().map_err(|_| ())?;
    if !meta.is_file() {
        return Err(());
    }
    let mut h = sha2::Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf).map_err(|_| ())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok((meta.dev(), meta.ino(), h.finalize().to_vec()))
}
struct ChildOutcome {
    success: bool,
    exit_code: Option<i32>,
    stderr: Vec<u8>,
}
async fn run_child(
    binary: &std::path::Path,
    device: &std::path::Path,
    grant: &std::path::Path,
    journal: &std::path::Path,
) -> Result<ChildOutcome, ()> {
    let mut child = Child(
        std::process::Command::new(binary)
            .arg("node-worker")
            .arg("--device-file")
            .arg(device)
            .arg("--grant-file")
            .arg(grant)
            .arg("--journal-dir")
            .arg(journal)
            .arg("--once")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|_| ())?,
    );
    let mut stderr = child.0.stderr.take().ok_or(())?;
    let reader = std::thread::spawn(move || -> Result<Vec<u8>, ()> {
        let mut captured = Vec::new();
        let mut overflow = false;
        let mut buf = [0u8; 1024];
        loop {
            let n = stderr.read(&mut buf).map_err(|_| ())?;
            if n == 0 {
                break;
            }
            let remaining = 4096usize.saturating_sub(captured.len());
            captured.extend_from_slice(&buf[..n.min(remaining)]);
            if n > remaining {
                overflow = true
            }
        }
        if overflow {
            Err(())
        } else {
            Ok(captured)
        }
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
    let status = loop {
        if let Some(status) = child.0.try_wait().map_err(|_| ())? {
            break status;
        }
        if tokio::time::Instant::now() >= deadline {
            let killed = child.0.kill().is_ok();
            let waited = child.0.wait().is_ok();
            let drained = reader.join().map_err(|_| ()).and_then(|x| x).is_ok();
            if !killed || !waited || !drained {
                return Err(());
            }
            return Err(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let stderr = reader.join().map_err(|_| ())??;
    Ok(ChildOutcome {
        success: status.success(),
        exit_code: status.code(),
        stderr,
    })
}
#[test]
#[ignore = "requires fresh v4 PG fixture, no Node schema, and a pinned isolated Node worker binary"]
fn real_identity_owner_effect_result_and_review() {
    owned_run(false);
}
#[test]
#[ignore = "requires a separate fresh v4 PG fixture, no Node schema, and a pinned isolated Node worker binary"]
fn real_identity_lost_response_restart_never_resends() {
    owned_run(true);
}
fn owned_run(lose: bool) {
    super::receipt_supervisor::run(run(lose, false)).expect("owned supervisor terminal");
}

async fn run(lose: bool, agent_dispatch: bool) {
    super::receipt_trace::install().expect("global trace collector");
    let path =
        PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").expect("fixture config"));
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|_| ())
        .unwrap();
    let m = f.metadata().map_err(|_| ()).unwrap();
    assert!(
        path.is_absolute()
            && m.is_file()
            && m.uid() == unsafe { libc::geteuid() }
            && m.permissions().mode() & 0o777 == 0o600
            && m.len() <= 65536
    );
    let mut bytes = Vec::new();
    Read::by_ref(&mut f)
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| ())
        .unwrap();
    assert!(bytes.len() <= 65536);
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| ()).unwrap();
    let fixture_field = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .expect("fixture field")
            .to_owned()
    };
    let app = fixture_field("app_url");
    let migration = fixture_field("migration_url");
    let target = super::receipt_target_guard::Target::open(&app, &migration)
        .map_err(|_| ())
        .unwrap();
    let tenant = fixture_field("tenant_a");
    let session_cookie = fixture_field("session_a");
    let actor = Actor {
        principal: fixture_field("principal_a"),
        membership: fixture_field("membership_a"),
    };
    let mut needles = vec![
        session_cookie.clone(),
        "SYNTHETIC_OWNER_TOKEN".to_owned(),
        "synthetic-node-session-secret-012345".to_owned(),
    ];
    if let Some((_, v)) = session_cookie.split_once('=') {
        needles.push(v.to_owned())
    }
    for raw in [&migration, &app] {
        needles.push(raw.clone());
        let u = url::Url::parse(raw).map_err(|_| ()).unwrap();
        let encoded = u.password().filter(|p| !p.is_empty()).ok_or(()).unwrap();
        needles.push(encoded.to_owned());
        let q = format!("p={}", encoded.replace('+', "%2B"));
        needles.push(
            url::form_urlencoded::parse(q.as_bytes())
                .next()
                .ok_or(())
                .unwrap()
                .1
                .into_owned(),
        );
    }
    let synthetic_node_token = format!("phn1_{}", "a".repeat(64));
    needles.push(synthetic_node_token.clone());
    let shared_needles = needles.clone();
    let guard = super::receipt_trace::Guard::new(needles);
    let outcome:Result<(),()>=async {
 let identity=PgIdentityStore::open(&app).await.map_err(|_|())?;if crate::control::initializer::checked_identity(&identity).await.map_err(|_|())?.3!=target.nonce(){return Err(())}target.check()?;let tid=TenantId::parse(&tenant).map_err(|_|())?;let nodes=PgNodeStore::open(&identity).await.map_err(|_|())?;
 let db=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;
 let auth=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-node-session-secret-012345").base_url("http://localhost:12345").base_path("/auth"),&identity).await.map_err(|_|())?;
 let mut session_headers=HeaderMap::new();session_headers.insert(axum::http::header::COOKIE,session_cookie.parse().map_err(|_|())?);let node_session=auth.authenticate(&session_headers).await.map_err(|_|())?.ok_or(())?;
 let origin="https://fixture.invalid";let challenge=nodes.challenge(&node_session,&tid,origin).await.map_err(|_|())?;let signing=SigningKey::from_bytes(&[19;32]);let proof=EnrollmentProof{version:1,server_origin:origin.into(),tenant:tenant.clone(),principal:actor.principal.clone(),challenge_id:challenge.id,nonce:challenge.nonce,expires_at:challenge.expires_at,local_node_id:"worker-fullchain".into(),public_key:hex::encode(signing.verifying_key().as_bytes())};let signature=hex::encode(signing.sign(&proof.canonical_bytes().map_err(|_|())?).to_bytes());let (node,token)=nodes.enroll_fixture(&node_session,&tid,origin,&proof,&signature).await.map_err(|_|())?;if token!=synthetic_node_token{return Err(())}
 let mut token_needles=shared_needles.clone();token_needles.push(token.clone());let token_guard=Arc::new(super::receipt_trace::Guard::new(token_needles));let tested:Result<(),()>=async {
 let mut human=CheckedTenant::open(&identity,&tid,&actor.principal).await.map_err(|_|())?;human.require_session(node_session.session_id());let channel=human.create_channel(&actor,"Full chain","fullchain-channel").await.map_err(|_|())?;let thread=human.create_thread(&actor,&channel,"Full chain","fullchain-thread").await.map_err(|_|())?;human.create_task(&actor,&thread,"fullchain-task","objective","required").await.map_err(|_|())?;
 let worker=WorkerScope::open(&identity,&tid,nodes.credential_proof(&token).await.map_err(|_|())?).await.map_err(|_|())?;let expiry=proof.expires_at+3600;worker.publish_grant(&channel,"fullchain-grant","opaque",None,expiry,1,true).await.map_err(|_|())?;let (operation,agent_context)=if agent_dispatch {
 use super::store::{PgAgentAuthority,superagent_adapter::{SubscriptionVersion,Wake,Dispatch,Epoch}};
 let auth=crate::identity::PgSessionAuthority::new(better_auth::AuthConfig::new("synthetic-node-session-secret-012345").base_url("http://localhost:12345").base_path("/auth"),&identity).await.map_err(|_|())?;
 let mut headers=HeaderMap::new();headers.insert(axum::http::header::COOKIE,session_cookie.parse().map_err(|_|())?);
 let session=auth.authenticate(&headers).await.map_err(|_|())?.ok_or(())?;
 let authority=PgAgentAuthority::fixture_owner(&identity,&tid,&session).await.map_err(|_|())?;
 let (agent_id,bearer)=authority.register(&actor,&channel,"fixture-model",1,600).await.map_err(|_|())?;
 let mut agent_needles=shared_needles.clone();agent_needles.extend([token.clone(),bearer.clone()]);let agent_guard=super::receipt_trace::Guard::new(agent_needles);
 let agent_result:Result<_,()>=async {
 let agent=authority.authenticate(&bearer,&channel).await.map_err(|_|())?;
 authority.issue_subscription(&actor,SubscriptionVersion{id:"fixture-sub",version:1,channel:&channel,principal:&actor.principal,member:&actor.membership,agent:&agent_id,model:"fixture-model",revision:1,human_allow_members:false,human_max_wait_seconds:86400,model_config_digest:"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",steps:3,tools:1,budget_ms:60000}).await.map_err(|_|())?;
 let digest="a".repeat(64);let wake=Wake{subscription:"fixture-sub",version:1,config_revision:"1",delivery:"fixture-delivery",digest:&digest,event:"issues",message:"synthetic wake",max_steps:3,max_tools:1,budget_ms:60000};
 let admitted=authority.begin(&agent).await.map_err(|_|())?.wake(&agent,&channel,"fixture-model",1,wake).await.map_err(|_|())?;
 let lease=authority.begin(&agent).await.map_err(|_|())?.acquire_run(&agent,&channel,"fixture-model",1,&admitted.run).await.map_err(|_|())?;
 let supervisor=super::store::superagent_model::ModelSupervisor::new();
 // Same numeric revision but a different actual model configuration must
 // fail before a model turn is reserved or any provider call is started.
 if !matches!(authority.run_model_turn(&agent,&channel,"fixture-model",1,&lease,&supervisor,"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",FixtureDispatchModel{thread:thread.clone(),node:node.node_id.clone()}).await,Err(super::store::superagent_model::ModelTurnError::Store(super::store::Error::Denied))){return Err(())}
 authority.run_model_turn(&agent,&channel,"fixture-model",1,&lease,&supervisor,"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",FixtureDispatchModel{thread:thread.clone(),node:node.node_id.clone()}).await.map_err(|_|())?;
 let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT call_id FROM pharos_superagent.model_tools WHERE tenant=$1 AND run=$2",vec![tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|())?.ok_or(())?;let call_id:String=row.try_get("","call_id").map_err(|_|())?;
 let dispatch=||Dispatch{call_id:&call_id,thread:&thread,node:&node.node_id,grant:"fullchain-grant",task_revision:1,grant_revision:1};
 let stale=Epoch{run:lease.run.clone(),epoch:lease.epoch+1};
 if !matches!(authority.begin(&agent).await.map_err(|_|())?.dispatch_task(&agent,&channel,"fixture-model",1,&stale,dispatch()).await,Err(super::store::Error::Conflict)){return Err(())}
 let wrong=Epoch{run:"other-run".into(),epoch:lease.epoch};
 if !matches!(authority.begin(&agent).await.map_err(|_|())?.dispatch_task(&agent,&channel,"fixture-model",1,&wrong,dispatch()).await,Err(super::store::Error::Conflict)){return Err(())}
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_superagent.run SET deadline_at=clock_timestamp()-interval '1 second' WHERE tenant=$1 AND id=$2",vec![tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|())?;
 if !matches!(authority.begin(&agent).await.map_err(|_|())?.dispatch_task(&agent,&channel,"fixture-model",1,&lease,dispatch()).await,Err(super::store::Error::Conflict)){return Err(())}
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_superagent.run SET deadline_at=clock_timestamp()+interval '60 seconds' WHERE tenant=$1 AND id=$2",vec![tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|())?;
 // The run lock is held by an owned independent backend while dispatch waits.
 // pg_blocking_pids proves the same transaction is blocked before deadline.
 let holder=crate::identity::control_connect(&migration,false).await.map_err(|_|())?;
 let holder_pid:i32=holder.query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_backend_pid() AS pid".to_owned())).await.map_err(|_|())?.ok_or(())?.try_get("","pid").map_err(|_|())?;
 let waiter_pid:i32=identity.database().query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT pg_backend_pid() AS pid".to_owned())).await.map_err(|_|())?.ok_or(())?.try_get("","pid").map_err(|_|())?;
 if holder_pid==waiter_pid{return Err(())}
 let held=holder.begin().await.map_err(|_|())?;
 held.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_superagent.run SET deadline_at=clock_timestamp()+interval '2 seconds' WHERE tenant=$1 AND id=$2",vec![tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|())?;
 let dispatch_tx=authority.begin(&agent).await.map_err(|_|())?;
 let release=async {let until=tokio::time::Instant::now()+Duration::from_secs(5);loop {let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT $1::int=ANY(pg_blocking_pids($2::int)) AS blocked",vec![holder_pid.into(),waiter_pid.into()])).await.map_err(|_|())?.ok_or(())?;if row.try_get::<bool>("","blocked").map_err(|_|())?{break}if tokio::time::Instant::now()>=until{return Err(())}tokio::time::sleep(Duration::from_millis(20)).await}tokio::time::sleep(Duration::from_secs(3)).await;held.commit().await.map_err(|_|())};
 let (blocked,released)=tokio::time::timeout(Duration::from_secs(12),async {tokio::join!(dispatch_tx.dispatch_task(&agent,&channel,"fixture-model",1,&lease,dispatch()),release)}).await.map_err(|_|())?;
 if !matches!(blocked,Err(super::store::Error::Conflict))||released.is_err(){return Err(())}
 let after=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT (SELECT count(*) FROM pharos_business.worker_attempts WHERE tenant_id=$1) AS attempts,(SELECT count(*) FROM pharos_superagent.node_effect_intent WHERE tenant=$1) AS intents",vec![tenant.clone().into()])).await.map_err(|_|())?.ok_or(())?;
 if after.try_get::<i64>("","attempts").map_err(|_|())?!=0||after.try_get::<i64>("","intents").map_err(|_|())?!=0{return Err(())}
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_superagent.run SET deadline_at=clock_timestamp()+interval '60 seconds' WHERE tenant=$1 AND id=$2",vec![tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|())?;
 use super::store::superagent_adapter::NextDispatch;
 if !matches!(authority.begin(&agent).await.map_err(|_|())?.dispatch_next(&agent,&channel,"fixture-model",1,&lease).await,Ok(NextDispatch::Dispatched)){return Err(())}
 let op:String=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT operation_id FROM pharos_superagent.node_effect_intent WHERE tenant=$1 AND run=$2 AND call_id=$3",vec![tenant.clone().into(),lease.run.clone().into(),call_id.clone().into()])).await.map_err(|_|())?.ok_or(())?.try_get("","operation_id").map_err(|_|())?;
 // Recovery reads the durable intent after the task has moved to queued and
 // the execution grant is revoked; neither current revision is re-derived.
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.worker_grants SET enabled=false WHERE tenant_id=$1 AND channel_id=$2 AND grant_id='fullchain-grant'",vec![tenant.clone().into(),channel.clone().into()])).await.map_err(|_|())?;
 if !matches!(authority.begin(&agent).await.map_err(|_|())?.dispatch_next(&agent,&channel,"fixture-model",1,&lease).await,Ok(NextDispatch::Recovered)){return Err(())}
 db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_business.worker_grants SET enabled=true WHERE tenant_id=$1 AND channel_id=$2 AND grant_id='fullchain-grant'",vec![tenant.clone().into(),channel.clone().into()])).await.map_err(|_|())?;
 let again=authority.begin(&agent).await.map_err(|_|())?.dispatch_task(&agent,&channel,"fixture-model",1,&lease,dispatch()).await.map_err(|_|())?;if op!=again{return Err(())}
 let exhausted=Dispatch{call_id:"different-call",thread:&thread,node:&node.node_id,grant:"fullchain-grant",task_revision:1,grant_revision:1};
 if !matches!(authority.begin(&agent).await.map_err(|_|())?.dispatch_task(&agent,&channel,"fixture-model",1,&lease,exhausted).await,Err(super::store::Error::Conflict)){return Err(())}
 let changed=Dispatch{call_id:&call_id,thread:&thread,node:&node.node_id,grant:"fullchain-grant",task_revision:2,grant_revision:1};
 if !matches!(authority.begin(&agent).await.map_err(|_|())?.dispatch_task(&agent,&channel,"fixture-model",1,&lease,changed).await,Err(super::store::Error::Conflict)){return Err(())}
 Ok((op,authority,agent,lease,call_id,supervisor,bearer,agent_id))
 }.with_subscriber(agent_guard.subscriber()).await;
 if !agent_guard.safe_and_observed(){return Err(())}let (op,authority,agent,lease,call_id,supervisor,bearer,agent_id)=agent_result?;(op,Some((authority,agent,lease,call_id,supervisor,bearer,agent_id,agent_guard)))
 } else {(human.worker_dispatch(&actor,"fullchain-dispatch",&channel,&thread,&node.node_id,"fullchain-grant",1).await.map_err(|_|())?,None)};
 let dir=tempfile::tempdir().map_err(|_|())?;std::fs::set_permissions(dir.path(),std::fs::Permissions::from_mode(0o700)).map_err(|_|())?;let effect_file=dir.path().join("owner-effects");private(&effect_file,b"")?;
 let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|_|())?;let base=format!("http://{}/",listener.local_addr().map_err(|_|())?);
 let effects=Arc::new(AtomicUsize::new(0));let inject_changed=Arc::new(AtomicBool::new(false));let changed_delivered=Arc::new(AtomicUsize::new(0));let changed_identity_valid=Arc::new(AtomicBool::new(false));let state=Bridge{identity:identity.clone(),nodes:nodes.clone(),tenant:tid.clone(),node:node.node_id.clone(),owner_token:"Bearer SYNTHETIC_OWNER_TOKEN".into(),expected_op:operation.clone(),origin:base.trim_end_matches('/').to_owned(),effect_file:effect_file.clone(),effects:effects.clone(),guard:token_guard.clone(),saved_command:Arc::new(Mutex::new(None)),inject_changed:inject_changed.clone(),changed_delivered:changed_delivered.clone(),changed_identity_valid:changed_identity_valid.clone(),lose};
 let app=Router::new().route("/api/v1/tenants/{tenant}/nodes/me",get(status)).route("/api/v1/tenants/{tenant}/nodes/me/grants/{id}",put(publish)).route("/api/v1/tenants/{tenant}/nodes/me/commands/claim",post(claim)).route("/api/v1/tenants/{tenant}/nodes/me/commands/{op}/receipt",post(receipt)).route("/api/v1/tenants/{tenant}/nodes/me/commands/{op}/cancel-control",post(cancel_control)).route("/api/v1/sessions/session-1/messages",post(owner_effect)).with_state(state);
 // Every Node route binds its path tenant and checks the real Node proof.
 let (stop_tx,stop_rx)=tokio::sync::oneshot::channel();let mut server=Server(Some(stop_tx),Some(tokio::spawn(async move {axum::serve(listener,app).with_graceful_shutdown(async {let _=stop_rx.await;}).await})));
 let runtime_outcome=CatchFixture::new(async {
 let client=reqwest::Client::builder().timeout(Duration::from_secs(10)).build().map_err(|_|())?;
 let wrong_tenant=client.get(format!("{base}api/v1/tenants/wrong-tenant/nodes/me")).header("Origin",base.trim_end_matches('/')).bearer_auth(&token).send().await.map_err(|_|())?;
 if wrong_tenant.status()!=StatusCode::FORBIDDEN{return Err(())}
 let wrong_token=client.get(format!("{base}api/v1/tenants/{tenant}/nodes/me")).header("Origin",base.trim_end_matches('/')).bearer_auth(format!("phn1_{}","0".repeat(64))).send().await.map_err(|_|())?;
 if wrong_token.status()!=StatusCode::FORBIDDEN{return Err(())}
 let wrong_origin=client.get(format!("{base}api/v1/tenants/{tenant}/nodes/me")).header("Origin","http://wrong.invalid").bearer_auth(&token).send().await.map_err(|_|())?;
 if wrong_origin.status()!=StatusCode::FORBIDDEN{return Err(())}
 let mut dropping_owner=if lose {Some(DroppingOwner::start(effect_file.clone(),operation.clone(),effects.clone())?)} else {None};
 let owner_base=dropping_owner.as_ref().map(|x|x.base.clone()).unwrap_or_else(||base.clone());
 let journal=dir.path().join("journal");std::fs::create_dir(&journal).map_err(|_|())?;std::fs::set_permissions(&journal,std::fs::Permissions::from_mode(0o700)).map_err(|_|())?;let device=dir.path().join("device");let grant=dir.path().join("grant");let owner_token=dir.path().join("owner-token");private(&owner_token,b"SYNTHETIC_OWNER_TOKEN")?;private(&device,json!({"base":base,"origin":base,"tenant":tenant,"nodeId":node.node_id,"credential":token}).to_string().as_bytes())?;private(&grant,json!({"base":base,"origin":base,"tenant":tenant,"nodeId":node.node_id,"grantId":"fullchain-grant","channelId":channel,"sessionRef":"opaque","sessionId":"session-1","projectRef":null,"ownerBase":owner_base,"ownerTokenFile":owner_token,"allowedOperations":["session.send"],"expiresAt":expiry,"revision":1,"enabled":true}).to_string().as_bytes())?;
 let binary=PathBuf::from(std::env::var_os("PHAROS_NODE_WORKER_BINARY").ok_or(())?);if !binary.is_absolute()||!binary.is_file(){return Err(())}let binary_before=executable_pin(&binary)?;
 let first=run_child(&binary,&device,&grant,&journal).await?;let mut cli_exits=vec![first.exit_code];if first.success==lose{return Err(())}
 if lose && first.stderr!=b"node-worker: operation outcome uncertain; reconciliation required\n"{return Err(())}if effects.load(Ordering::SeqCst)!=1 || std::fs::read(&effect_file).map_err(|_|())?!=format!("{operation}\n").as_bytes(){return Err(())}
 if lose {
 if let Some((authority,agent,lease,call_id,supervisor,bearer,agent_id,agent_guard))=agent_context.as_ref() {
  use super::store::superagent_adapter::NodeSettlement;
  let outcome=async {authority.begin(agent).await.map_err(|_|())?.settle_node_effect(agent,&channel,"fixture-model",1,lease,call_id).await.map_err(|_|())}.with_subscriber(agent_guard.subscriber()).await?;
  if outcome!=NodeSettlement::Unknown||!agent_guard.safe_and_observed(){return Err(())}
 }
 if dropping_owner.as_ref().ok_or(())?.closed.load(Ordering::SeqCst)!=1{return Err(())}let second=run_child(&binary,&device,&grant,&journal).await?;cli_exits.push(second.exit_code);if !second.success||!second.stderr.is_empty(){return Err(())}if effects.load(Ordering::SeqCst)!=1 || std::fs::read(&effect_file).map_err(|_|())?!=format!("{operation}\n").as_bytes(){return Err(())}if dropping_owner.as_ref().ok_or(())?.closed.load(Ordering::SeqCst)!=1{return Err(())}
 // Controlled adversarial re-delivery of the actual captured command, changed
 // only in objective: the persistent worker journal must reject it before POST.
 let before=canonical(&db,&tenant).await?;inject_changed.store(true,Ordering::SeqCst);
 let changed=run_child(&binary,&device,&grant,&journal).await?;cli_exits.push(changed.exit_code);
 if changed.success || changed.stderr!=b"node-worker: operation redelivery mismatch\n" || changed_delivered.load(Ordering::SeqCst)!=1 || !changed_identity_valid.load(Ordering::SeqCst){return Err(())}
 if effects.load(Ordering::SeqCst)!=1 || dropping_owner.as_ref().ok_or(())?.closed.load(Ordering::SeqCst)!=1 || before!=canonical(&db,&tenant).await? || std::fs::read(&effect_file).map_err(|_|())?!=format!("{operation}\n").as_bytes(){return Err(())}
 dropping_owner.as_mut().ok_or(())?.stop()?;let task=human.task(&actor,&thread).await.map_err(|_|())?;if task.state!="uncertain"{return Err(())}}
 else {
 if let Some((authority,agent,lease,call_id,supervisor,bearer,agent_id,agent_guard))=agent_context.as_ref() {
  use super::store::superagent_adapter::NodeSettlement;
  let settled_result:Result<(),()>=async {
  if !matches!(authority.begin(agent).await.map_err(|_|())?.settle_node_effect(agent,&channel,"fixture-model",1,lease,"other-call").await,Err(super::store::Error::Conflict)){return Err(())}
  let settled=authority.begin(agent).await.map_err(|_|())?.settle_node_effect(agent,&channel,"fixture-model",1,lease,call_id).await.map_err(|_|())?;
  use sha2::Digest;let digest=format!("{:x}",sha2::Sha256::digest(b"synthetic result"));
  if settled!=(NodeSettlement::Terminal{result_digest:digest,review_required:true}){return Err(())}
  authority.run_model_turn(agent,&channel,"fixture-model",1,lease,supervisor,"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",FixtureFinalModel).await.map_err(|_|())?;
  let r=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT r.status,c.active_run FROM pharos_superagent.run r JOIN pharos_superagent.channel c ON (c.tenant,c.channel)=(r.tenant,r.channel) WHERE r.tenant=$1 AND r.id=$2",vec![tenant.clone().into(),lease.run.clone().into()])).await.map_err(|_|())?.ok_or(())?;
  let state:String=r.try_get("","status").map_err(|_|())?;let active:Option<String>=r.try_get("","active_run").map_err(|_|())?;if state!="completed"||active.is_some(){return Err(())}
  // Revoke a separate Channel binding while its actual blocking ModelPort is
  // running; the late turn must fail reauthorization and remain fenced.
  use super::store::superagent_adapter::{SubscriptionVersion,Wake};
  let channel_b=human.create_channel(&actor,"Revoked model","model-revoke-channel").await.map_err(|_|())?;
  db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_agents.bindings(tenant_id,agent_id,channel_id,model_ref,config_revision) VALUES($1,$2,$3,'fixture-model',1)",vec![tenant.clone().into(),agent_id.clone().into(),channel_b.clone().into()])).await.map_err(|_|())?;
  let proof_b=authority.authenticate(bearer,&channel_b).await.map_err(|_|())?;
  authority.issue_subscription(&actor,SubscriptionVersion{id:"revoke-sub",version:1,channel:&channel_b,principal:&actor.principal,member:&actor.membership,agent:agent_id,model:"fixture-model",revision:1,human_allow_members:false,human_max_wait_seconds:86400,model_config_digest:"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",steps:3,tools:1,budget_ms:60000}).await.map_err(|_|())?;
  let revoke_digest="c".repeat(64);let wake=Wake{subscription:"revoke-sub",version:1,config_revision:"1",delivery:"revoke-delivery",digest:&revoke_digest,event:"issues",message:"revoke wake",max_steps:3,max_tools:1,budget_ms:60000};
  let revoked_run=authority.begin(&proof_b).await.map_err(|_|())?.wake(&proof_b,&channel_b,"fixture-model",1,wake).await.map_err(|_|())?;
  let revoked_lease=authority.begin(&proof_b).await.map_err(|_|())?.acquire_run(&proof_b,&channel_b,"fixture-model",1,&revoked_run.run).await.map_err(|_|())?;
  let (started_tx,started_rx)=tokio::sync::oneshot::channel();let (release_tx,release_rx)=std::sync::mpsc::channel();let revoke_calls=Arc::new(AtomicUsize::new(0));
  let revoke=async {started_rx.await.map_err(|_|())?;authority.revoke_channel(&actor,&channel_b,agent_id).await.map_err(|_|())?;release_tx.send(()).map_err(|_|())};
  let model=authority.run_model_turn(&proof_b,&channel_b,"fixture-model",1,&revoked_lease,supervisor,"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",DeadlineModel{started:Some(started_tx),release:release_rx,calls:revoke_calls.clone()});
  let (outcome,revoked)=tokio::time::timeout(Duration::from_secs(10),async {tokio::join!(model,revoke)}).await.map_err(|_|())?;
  if outcome.is_ok()||revoked.is_err()||revoke_calls.load(Ordering::SeqCst)!=1{return Err(())}
  let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT r.status,c.active_run,(SELECT count(*) FROM pharos_superagent.model_turns m WHERE m.tenant=r.tenant AND m.run=r.id AND m.state='applied') AS applied FROM pharos_superagent.run r JOIN pharos_superagent.channel c ON (c.tenant,c.channel)=(r.tenant,r.channel) WHERE r.tenant=$1 AND r.id=$2",vec![tenant.clone().into(),revoked_run.run.clone().into()])).await.map_err(|_|())?.ok_or(())?;
  let status:String=row.try_get("","status").map_err(|_|())?;let active:Option<String>=row.try_get("","active_run").map_err(|_|())?;let applied:i64=row.try_get("","applied").map_err(|_|())?;
  if status!="modeling"||active.as_deref()!=Some(revoked_run.run.as_str())||applied!=0{return Err(())}
  // Owner rotates configuration while a real blocking model call is in flight.
  // The old subscription must reject its late result despite unchanged Agent revision.
  let channel_c=human.create_channel(&actor,"Rotated model","model-rotation-channel").await.map_err(|_|())?;
  db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"INSERT INTO pharos_agents.bindings(tenant_id,agent_id,channel_id,model_ref,config_revision) VALUES($1,$2,$3,'fixture-model',1)",vec![tenant.clone().into(),agent_id.clone().into(),channel_c.clone().into()])).await.map_err(|_|())?;
  let proof_c=authority.authenticate(bearer,&channel_c).await.map_err(|_|())?;
  let config=|version,digest:&'static str|SubscriptionVersion{id:"rotation-sub",version,channel:&channel_c,principal:&actor.principal,member:&actor.membership,agent:agent_id,model:"fixture-model",revision:1,human_allow_members:false,human_max_wait_seconds:86400,model_config_digest:digest,steps:3,tools:1,budget_ms:60000};
  authority.issue_subscription(&actor,config(1,"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")).await.map_err(|_|())?;
  let rotation_digest="d".repeat(64);let wake=Wake{subscription:"rotation-sub",version:1,config_revision:"1",delivery:"rotation-delivery",digest:&rotation_digest,event:"issues",message:"rotation wake",max_steps:3,max_tools:1,budget_ms:60000};
  let rotation=authority.begin(&proof_c).await.map_err(|_|())?.wake(&proof_c,&channel_c,"fixture-model",1,wake).await.map_err(|_|())?;
  let rotation_lease=authority.begin(&proof_c).await.map_err(|_|())?.acquire_run(&proof_c,&channel_c,"fixture-model",1,&rotation.run).await.map_err(|_|())?;
  let (started_tx,started_rx)=tokio::sync::oneshot::channel();let (release_tx,release_rx)=std::sync::mpsc::channel();let rotation_calls=Arc::new(AtomicUsize::new(0));
  let rotate=async {started_rx.await.map_err(|_|())?;authority.revoke_subscription(&actor,"rotation-sub",1,&channel_c).await.map_err(|_|())?;authority.revoke_subscription(&actor,"rotation-sub",1,&channel_c).await.map_err(|_|())?;if !matches!(authority.revoke_subscription(&actor,"rotation-sub",99,&channel_c).await,Err(super::store::Error::Conflict)){return Err(())}authority.issue_subscription(&actor,config(2,"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")).await.map_err(|_|())?;release_tx.send(()).map_err(|_|())};
  let model=authority.run_model_turn(&proof_c,&channel_c,"fixture-model",1,&rotation_lease,supervisor,"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",DeadlineModel{started:Some(started_tx),release:release_rx,calls:rotation_calls.clone()});
  let (outcome,rotated)=tokio::time::timeout(Duration::from_secs(10),async {tokio::join!(model,rotate)}).await.map_err(|_|())?;
  if outcome.is_ok()||rotated.is_err()||rotation_calls.load(Ordering::SeqCst)!=1{return Err(())}
  let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT r.status,c.active_run,(SELECT count(*) FROM pharos_superagent.model_turns m WHERE m.tenant=r.tenant AND m.run=r.id AND m.state='applied') AS applied FROM pharos_superagent.run r JOIN pharos_superagent.channel c ON (c.tenant,c.channel)=(r.tenant,r.channel) WHERE r.tenant=$1 AND r.id=$2",vec![tenant.clone().into(),rotation.run.clone().into()])).await.map_err(|_|())?.ok_or(())?;
  if row.try_get::<String>("","status").map_err(|_|())?!="modeling"||row.try_get::<Option<String>>("","active_run").map_err(|_|())?.as_deref()!=Some(rotation.run.as_str())||row.try_get::<i64>("","applied").map_err(|_|())?!=0{return Err(())}
  // A real blocking ModelPort returns only after the DB deadline has elapsed.
  // Its late result must never be applied or release the newly acquired run.
  let late_digest="b".repeat(64);let wake=Wake{subscription:"fixture-sub",version:1,config_revision:"1",delivery:"late-delivery",digest:&late_digest,event:"issues",message:"late wake",max_steps:3,max_tools:1,budget_ms:60000};
  let late=authority.begin(agent).await.map_err(|_|())?.wake(agent,&channel,"fixture-model",1,wake).await.map_err(|_|())?;
  db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,"UPDATE pharos_superagent.run SET deadline_at=clock_timestamp()+interval '1 second' WHERE tenant=$1 AND id=$2",vec![tenant.clone().into(),late.run.clone().into()])).await.map_err(|_|())?;
  let late_lease=authority.begin(agent).await.map_err(|_|())?.acquire_run(agent,&channel,"fixture-model",1,&late.run).await.map_err(|_|())?;
  let (started_tx,started_rx)=tokio::sync::oneshot::channel();let (release_tx,release_rx)=std::sync::mpsc::channel();let calls=Arc::new(AtomicUsize::new(0));
  let release=async {started_rx.await.map_err(|_|())?;tokio::time::sleep(Duration::from_secs(2)).await;release_tx.send(()).map_err(|_|())};
  let run=authority.run_model_turn(agent,&channel,"fixture-model",1,&late_lease,supervisor,"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",DeadlineModel{started:Some(started_tx),release:release_rx,calls:calls.clone()});
  let (outcome,released)=tokio::time::timeout(Duration::from_secs(10),async {tokio::join!(run,release)}).await.map_err(|_|())?;
  if outcome.is_ok()||released.is_err()||calls.load(Ordering::SeqCst)!=1{return Err(())}
  if !supervisor.drain(tokio::time::Instant::now()+Duration::from_secs(2)).await{return Err(())}
  let late_row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT r.status,c.active_run,(SELECT count(*) FROM pharos_superagent.model_turns m WHERE m.tenant=r.tenant AND m.run=r.id AND m.state='applied') AS applied FROM pharos_superagent.run r JOIN pharos_superagent.channel c ON (c.tenant,c.channel)=(r.tenant,r.channel) WHERE r.tenant=$1 AND r.id=$2",vec![tenant.clone().into(),late.run.clone().into()])).await.map_err(|_|())?.ok_or(())?;
  let state:String=late_row.try_get("","status").map_err(|_|())?;let active:Option<String>=late_row.try_get("","active_run").map_err(|_|())?;let applied:i64=late_row.try_get("","applied").map_err(|_|())?;
  if state!="modeling"||active.as_deref()!=Some(late.run.as_str())||applied!=0{return Err(())}Ok(())
  }.with_subscriber(agent_guard.subscriber()).await;if !agent_guard.safe_and_observed(){return Err(())}settled_result?;
 }
 let task=human.task(&actor,&thread).await.map_err(|_|())?;if task.state!="awaiting_review"||task.result.as_deref()!=Some("synthetic result"){return Err(())}use sha2::Digest;let digest=format!("{:x}",sha2::Sha256::digest(b"synthetic result"));
 let before=canonical(&db,&tenant).await?;
 if !matches!(human.worker_review(&actor,&channel,&thread,task.revision+1,&digest,true).await,Err(super::store::Error::Conflict)){return Err(())}
 if !matches!(human.worker_review(&actor,&channel,&thread,task.revision,&"0".repeat(64),true).await,Err(super::store::Error::Conflict)){return Err(())}
 if before!=canonical(&db,&tenant).await?{return Err(())}
 human.worker_review(&actor,&channel,&thread,task.revision,&digest,true).await.map_err(|_|())?;
 human.worker_review(&actor,&channel,&thread,task.revision,&digest,true).await.map_err(|_|())?;if human.task(&actor,&thread).await.map_err(|_|())?.state!="completed"{return Err(())}}
 if executable_pin(&binary)?!=binary_before{return Err(())}
 if let Some(path)=std::env::var_os("PHAROS_TEST_WORKER_EVIDENCE_DIR") {export_evidence(&PathBuf::from(path),if lose {"loss"}else{"normal"},&operation,1,&binary_before.2,&effect_file,&journal,&cli_exits)?;}
 let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT (SELECT count(*) FROM pharos_business.worker_attempts WHERE tenant_id=$1 AND operation_id=$2) AS attempts,(SELECT count(*) FROM pharos_business.receipts WHERE tenant_id=$1 AND operation='task-operation' AND object_id=$2) AS receipts",vec![tenant.into(),operation.into()])).await.map_err(|_|())?.ok_or(())?;if row.try_get::<i64>("","attempts").map_err(|_|())?!=1||row.try_get::<i64>("","receipts").map_err(|_|())?!=1{return Err(())}
 Ok(())
 }).await;
 server.stop().await?;runtime_outcome??;Ok(())
 }.with_subscriber(token_guard.subscriber()).await;if !token_guard.safe_and_observed(){return Err(())}tested
 }.with_subscriber(guard.subscriber()).await;
    assert!(
        guard.safe_and_observed()
            && outcome.is_ok()
            && target.check().is_ok()
            && !SERVER_DRAIN_FAILED.load(Ordering::SeqCst),
        "PG worker fullchain fixture failed; details suppressed"
    );
    drop(f);
}
