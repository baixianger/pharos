//! Process-level regression: committed POST with untrustworthy 200 response.
use serde_json::{json, Value};
use std::{fs, io::{Read, Write}, net::{TcpListener, TcpStream}, os::unix::fs::{PermissionsExt, OpenOptionsExt},
    process::Command, sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}}, thread, time::Duration};

const SECRET: &str = "synthetic-session-token-do-not-print";
const ANSWER: &str = "synthetic-private-answer-do-not-print";

// Same bounded loopback HTTP/1.1 pattern as tests/node_worker.rs; never print
// requests or credentials. Count every POST, including any automatic retry.
fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut data=Vec::new(); let mut buf=[0u8;4096];
    let (end,len)=loop {
        let n=stream.read(&mut buf).unwrap(); assert!(n>0); data.extend_from_slice(&buf[..n]);
        assert!(data.len() <= 131072);
        if let Some(i)=data.windows(4).position(|w| w==b"\r\n\r\n") {
            let head=std::str::from_utf8(&data[..i]).unwrap();
            let len=head.lines().find_map(|l| l.split_once(':').and_then(|(k,v)| k.eq_ignore_ascii_case("content-length").then(||v.trim().parse::<usize>().ok()).flatten())).unwrap_or(0);
            break (i+4,len);
        }
    };
    while data.len()<end+len { let n=stream.read(&mut buf).unwrap(); assert!(n>0); data.extend_from_slice(&buf[..n]); }
    (String::from_utf8(data[..end].to_vec()).unwrap(),data[end..end+len].to_vec())
}
fn response(stream: &mut TcpStream, body: &[u8]) {
    let head=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len());
    let _=stream.write_all(head.as_bytes()); let _=stream.write_all(body);
}
fn private(path: &std::path::Path, body: &[u8]) {
    let mut f=fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).unwrap(); f.write_all(body).unwrap();
}
fn input(op: &str) -> Value {
    if op == "create" { json!({"kind":"clarification","question":ANSWER,"options":[],"eligible":"reviewers","expiresAt":null}) }
    else { json!({"revision":3,"answer":{"optionId":"approve","text":ANSWER}}) }
}
fn run_case(op: &'static str, reply: Vec<u8>, expect_success: bool) {
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base=format!("http://{}",listener.local_addr().unwrap());
    let done=Arc::new(AtomicBool::new(false)); let posts=Arc::new(AtomicUsize::new(0));
    let gets=Arc::new(AtomicUsize::new(0)); let payload_ok=Arc::new(AtomicBool::new(false));
    let (stop,post_count,get_count,matched)=(done.clone(),posts.clone(),gets.clone(),payload_ok.clone());
    let server=thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream,_)) => {
                    let (head,body)=read_request(&mut stream);
                    assert!(head.contains(&format!("better-auth.session_token={SECRET}")));
                    let first=head.lines().next().unwrap();
                    if first.starts_with("GET ") {
                        get_count.fetch_add(1,Ordering::SeqCst);
                        response(&mut stream,json!({"requests":[{"id":"request-1","channelId":"channel-1","threadId":"thread-1","sourceKind":"thread","state":"pending","revision":3}]}).to_string().as_bytes());
                    } else {
                        assert!(first.starts_with("POST "));
                        post_count.fetch_add(1,Ordering::SeqCst);
                        let parsed: Value=serde_json::from_slice(&body).unwrap();
                        matched.store(parsed==input(op),Ordering::SeqCst);
                        response(&mut stream,&reply);
                    }
                },
                Err(e) if e.kind()==std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(5)),
                Err(_) => panic!("fixture accept failed"),
            }
        }
    });
    let dir=tempfile::tempdir().unwrap(); fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700)).unwrap();
    let session=dir.path().join("session.json"); let answer=dir.path().join("answer.json");
    let normalized=format!("{base}/");
    private(&session,json!({"version":1,"authKind":"cookie","base":normalized,"origin":normalized,"cookie":format!("better-auth.session_token={SECRET}")}).to_string().as_bytes());
    private(&answer,input(op).to_string().as_bytes());
    let mut command=Command::new(env!("CARGO_BIN_EXE_pharos"));
    command.env_clear().args(["human-request",op,"--base-url",&base,"--origin",&base,
        "--cookie-file",session.to_str().unwrap(),"--tenant","tenant-1","--channel","channel-1"]);
    if op=="create" { command.args(["--thread","thread-1"]); }
    else { command.args(["--request","request-1"]); }
    let out=command.args(["--body-file",answer.to_str().unwrap(),"--idempotency-key","synthetic-key"]).output().unwrap();
    // Keep accepting briefly after child exit to observe delayed automatic retries.
    thread::sleep(Duration::from_millis(250)); done.store(true,Ordering::SeqCst); server.join().unwrap();
    assert_eq!(gets.load(Ordering::SeqCst),if op=="create" {0} else {1}); assert_eq!(posts.load(Ordering::SeqCst),1);
    assert!(payload_ok.load(Ordering::SeqCst)); assert_eq!(out.status.success(),expect_success);
    let stderr=String::from_utf8(out.stderr).unwrap(); let stdout=String::from_utf8(out.stdout).unwrap();
    assert!(!stderr.contains(SECRET) && !stderr.contains(ANSWER) && !stdout.contains(SECRET));
    if expect_success {
        let v:Value=serde_json::from_str(&stdout).unwrap();
        if op=="create" {
            assert_eq!(v["request"]["id"],"request-1"); assert_eq!(v["request"]["channelId"],"channel-1"); assert_eq!(v["request"]["threadId"],"thread-1");
        } else { assert_eq!(v["requestId"],"request-1"); assert_eq!(v["revision"],3); assert_eq!(v["delivery"],"pending"); assert!(!stdout.contains(ANSWER)); }
        assert!(stderr.is_empty());
    } else {
        assert_eq!(stderr.trim(),"human-request: invalid API response; outcome may be unknown");
        assert!(stdout.is_empty()); assert!(!stdout.contains(ANSWER));
    }
}
fn valid() -> Value { json!({"decision":{"id":"decision-1","requestId":"request-1","revision":3,"answer":{"optionId":"approve","text":ANSWER},"delivery":"pending"}}) }

#[test]
fn human_decision_bad_success_response_is_unknown_and_never_retried() {
    let mut wrong_id=valid(); wrong_id["decision"]["requestId"]=json!("foreign");
    let mut wrong_revision=valid(); wrong_revision["decision"]["revision"]=json!(4);
    let mut wrong_answer=valid(); wrong_answer["decision"]["answer"]["text"]=json!("different");
    for body in [format!("{{broken {SECRET} {ANSWER}").into_bytes(),wrong_id.to_string().into_bytes(),wrong_revision.to_string().into_bytes(),wrong_answer.to_string().into_bytes(),vec![b'x';65537]] {
        run_case("decide",body,false);
    }
}
#[test]
fn human_decision_matching_success_response_is_accepted() { run_case("decide",valid().to_string().into_bytes(),true); }

fn valid_create() -> Value { json!({"request":{"id":"request-1","channelId":"channel-1","threadId":"thread-1","sourceKind":"thread","state":"pending","revision":1,"kind":"clarification","question":ANSWER,"options":[]}}) }
#[test]
fn human_create_bad_success_response_is_unknown_and_never_retried() {
    let mut foreign_channel=valid_create(); foreign_channel["request"]["channelId"]=json!("foreign-channel");
    let mut foreign_thread=valid_create(); foreign_thread["request"]["threadId"]=json!("foreign-thread");
    let mut missing_id=valid_create(); missing_id["request"].as_object_mut().unwrap().remove("id");
    for body in [format!("{{broken {SECRET} {ANSWER}").into_bytes(),vec![b'x';65537],foreign_channel.to_string().into_bytes(),foreign_thread.to_string().into_bytes(),missing_id.to_string().into_bytes()] {
        run_case("create",body,false);
    }
}
#[test]
fn human_create_matching_success_response_is_accepted() { run_case("create",valid_create().to_string().into_bytes(),true); }
