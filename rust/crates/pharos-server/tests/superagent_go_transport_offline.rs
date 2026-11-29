#![cfg(feature = "superagent")]
use pharos_server::superagent::{
    rig_adapter::{self, RigModelPort},
    ModelPort, Scope,
};
use rig_core::providers::openai::OpenAIConfig;
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    time::Duration,
};

#[test]
fn two_turns_same_client_separate_runtimes_loopback_keepalive() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let (tx, rx) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let until = std::time::Instant::now() + Duration::from_secs(8);
        while std::time::Instant::now() < until {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        // Listener is nonblocking; accepted streams must be switched
                        // back to blocking or the first request read can WouldBlock.
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(6)))
                            .unwrap();
                        let mut buf = Vec::new();
                        loop {
                            let mut chunk = [0u8; 4096];
                            let n = match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => n,
                            };
                            buf.extend_from_slice(&chunk[..n]);
                            let Some(end) = buf.windows(4).position(|x| x == b"\r\n\r\n") else {
                                continue;
                            };
                            let header = String::from_utf8_lossy(&buf[..end]);
                            let len: usize = header
                                .lines()
                                .find_map(|line| {
                                    line.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .map(|v| v.trim().parse().unwrap())
                                })
                                .unwrap();
                            if buf.len() < end + 4 + len {
                                continue;
                            }
                            let body: Value =
                                serde_json::from_slice(&buf[end + 4..end + 4 + len]).unwrap();
                            tx.send(body).unwrap();
                            let response = json!({"id":"offline","object":"chat.completion","model":"glm-5.3-flash","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}).to_string();
                            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}", response.len(), response).unwrap();
                            stream.flush().unwrap();
                            buf.drain(..end + 4 + len);
                        }
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(_) => break,
            }
        }
    });
    let http = rig_reqwest::reqwest::Client::builder()
        .no_proxy()
        .retry(rig_reqwest::reqwest::retry::never())
        .build()
        .unwrap();
    let provider = OpenAIConfig::new("dummy")
        .with_base_url(format!("http://{address}/v1"))
        .connect(rig_reqwest::ReqwestClient::from(http));
    let mut port = RigModelPort {
        model: provider.chat("glm-5.3-flash").erase(),
        tools: vec![],
        instructions: "fixture".into(),
        max_tokens: 1024,
        timeout: Duration::from_secs(3),
    };
    let scope = Scope {
        tenant: "fixture".into(),
        channel: "fixture".into(),
        member_instance: String::new(),
        model_ref: String::new(),
        principal: "fixture".into(),
        agent: "fixture".into(),
    };
    let first = port.turn(&scope, &[rig_adapter::user_message("first").unwrap()]);
    let second = port.turn(&scope, &[rig_adapter::user_message("second").unwrap()]);
    println!(
        "first_ok={} second_ok={} second_error={:?}",
        first.is_ok(),
        second.is_ok(),
        second.as_ref().err()
    );
    let observed = rx.try_iter().count();
    println!("loopback_requests={observed}");
    server.join().unwrap();
    assert!(first.is_ok());
    assert!(second.is_ok());
    assert_eq!(observed, 2);
}
