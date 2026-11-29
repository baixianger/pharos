use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
fn put(p: &std::path::Path, s: &str) {
    fs::write(p, s).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
}
struct Fixture {
    root: tempfile::TempDir,
    sends: Arc<AtomicUsize>,
    claims: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    cmd: Value,
}
impl Fixture {
    fn new(lose: bool, stale: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let exp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600;
        let cmd = json!({"operationId":"op-1","attemptId":"op-1","threadId":"thread-1","channelId":"channel-1","nodeId":"ed25519:abc","grantId":"grant-1","grantRevision":if stale {2}else{1},"sessionRef":"opaque","projectRef":null,"leaseEpoch":1,"leaseExpiresAt":exp,"operation":"session.send","objective":"hello"});
        let sends = Arc::new(AtomicUsize::new(0));
        let claims = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (ss, cc, stop2, c) = (sends.clone(), claims.clone(), stop.clone(), cmd.clone());
        let handle = thread::spawn(move || {
            let mut lost = false;
            while !stop2.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        serve(stream, &c, &ss, &cc, lose, &mut lost, exp)
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        });
        let device = json!({"base":base,"origin":base,"tenant":"tenant-1","nodeId":"ed25519:abc","credential":"DEVICE_SECRET"});
        let grant = json!({"base":base,"origin":base,"tenant":"tenant-1","nodeId":"ed25519:abc","grantId":"grant-1","channelId":"channel-1","sessionRef":"opaque","sessionId":"session-1","projectRef":null,"ownerBase":base,"ownerTokenFile":root.path().join("token"),"allowedOperations":["session.send"],"expiresAt":exp,"revision":1,"enabled":true});
        put(&root.path().join("device"), &device.to_string());
        put(&root.path().join("grant"), &grant.to_string());
        put(&root.path().join("token"), "OWNER_SECRET");
        fs::create_dir(root.path().join("journal")).unwrap();
        fs::set_permissions(
            root.path().join("journal"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        Self {
            root,
            sends,
            claims,
            stop,
            thread: Some(handle),
            cmd,
        }
    }
    fn run(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_pharos"))
            .arg("node-worker")
            .arg("--device-file")
            .arg(self.root.path().join("device"))
            .arg("--grant-file")
            .arg(self.root.path().join("grant"))
            .arg("--journal-dir")
            .arg(self.root.path().join("journal"))
            .arg("--once")
            .output()
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap();
    }
}
fn serve(
    mut stream: TcpStream,
    cmd: &Value,
    sends: &AtomicUsize,
    claims: &AtomicUsize,
    lose: bool,
    lost: &mut bool,
    exp: u64,
) {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut data = Vec::new();
    let mut b = [0; 4096];
    let (end, len) = loop {
        let n = stream.read(&mut b).unwrap();
        if n == 0 {
            return;
        }
        data.extend_from_slice(&b[..n]);
        if let Some(i) = data.windows(4).position(|x| x == b"\r\n\r\n") {
            let h = String::from_utf8_lossy(&data[..i]);
            let len = h
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .and_then(|x| x.parse::<usize>().ok())
                })
                .unwrap_or(0);
            break (i + 4, len);
        }
    };
    while data.len() < end + len {
        let n = stream.read(&mut b).unwrap();
        if n == 0 {
            return;
        }
        data.extend_from_slice(&b[..n]);
    }
    let head = String::from_utf8_lossy(&data[..end]);
    let first = head.lines().next().unwrap();
    let body: Value = serde_json::from_slice(&data[end..end + len]).unwrap_or(Value::Null);
    let out = if first.starts_with("GET /api/v1/tenants/tenant-1/nodes/me ") {
        assert!(head
            .to_lowercase()
            .contains("authorization: bearer device_secret"));
        json!({"nodeId":"ed25519:abc"})
    } else if first.contains("/grants/grant-1 ") {
        json!({"ok":true})
    } else if first.contains("/commands/claim ") {
        claims.fetch_add(1, Ordering::SeqCst);
        json!({"command":cmd})
    } else if first.contains("/cancel-control ") {
        json!({"cancelRevision":null})
    } else if first.contains("/commands/op-1/receipt ") {
        if body["kind"] == "completed" && lose && !*lost {
            *lost = true;
            return;
        }
        if body["kind"] == "started" {
            json!({"ok":true,"leaseExpiresAt":exp})
        } else {
            json!({"ok":true})
        }
    } else if first.contains("/sessions/session-1/messages ") {
        assert!(head
            .to_lowercase()
            .contains("authorization: bearer owner_secret"));
        assert_eq!(body, json!({"text":"hello","requestId":"op-1"}));
        sends.fetch_add(1, Ordering::SeqCst);
        json!({"sessionId":"session-1","status":"completed","assistantText":["answer"]})
    } else {
        panic!("unexpected {first}")
    };
    let s = out.to_string();
    write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",s.len(),s).unwrap();
}
#[test]
fn lost_receipt_reopens_without_resending() {
    let f = Fixture::new(true, false);
    assert!(!f.run().status.success());
    let j: Value =
        serde_json::from_slice(&fs::read(f.root.path().join("journal/op-1.json")).unwrap())
            .unwrap();
    assert_eq!(j["state"], "pending_receipt");
    assert_eq!(j["result"], "answer");
    let out = f.run();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(f.sends.load(Ordering::SeqCst), 1);
    assert!(!String::from_utf8_lossy(&out.stderr).contains("SECRET"));
}
#[test]
fn stale_grant_and_crash_never_send() {
    let f = Fixture::new(false, true);
    assert!(!f.run().status.success());
    assert_eq!(f.sends.load(Ordering::SeqCst), 0);
    let f = Fixture::new(false, false);
    put(
        &f.root.path().join("journal/op-1.json"),
        &json!({"state":"external_start","command":f.cmd}).to_string(),
    );
    assert!(!f.run().status.success());
    assert_eq!(f.sends.load(Ordering::SeqCst), 0);
    assert_eq!(f.claims.load(Ordering::SeqCst), 0);
}
#[test]
fn wrong_tenant_and_hook_are_rejected() {
    let f = Fixture::new(false, false);
    let p = f.root.path().join("grant");
    let mut g: Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
    g["tenant"] = json!("other");
    put(&p, &g.to_string());
    assert!(!f.run().status.success());
    assert_eq!(f.claims.load(Ordering::SeqCst), 0);
    let out = Command::new(env!("CARGO_BIN_EXE_pharos"))
        .args(["hook", "--", "node-worker", "--once"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
}

#[test]
fn wrong_channel_never_reaches_owner() {
    let f = Fixture::new(false, false);
    let p = f.root.path().join("grant");
    let mut grant: Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
    grant["channelId"] = json!("other-channel");
    put(&p, &grant.to_string());
    assert!(!f.run().status.success());
    assert_eq!(f.sends.load(Ordering::SeqCst), 0);
}

#[test]
fn invalid_epoch_never_reaches_owner() {
    let f = Fixture::new(false, false);
    let mut command = f.cmd.clone();
    command["leaseEpoch"] = json!(0);
    put(
        &f.root.path().join("journal/op-1.json"),
        &json!({"state":"accepted","command":command}).to_string(),
    );
    assert!(!f.run().status.success());
    assert_eq!(f.sends.load(Ordering::SeqCst), 0);
}
