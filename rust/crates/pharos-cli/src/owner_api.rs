//! Existing owner API policy shared by Session and pairing CLI commands.
use serde_json::Value;
use std::{collections::HashMap, time::Duration};
pub(crate) fn request(
    method: &str,
    path: &[String],
    body: Value,
    options: &HashMap<String, String>,
) -> Result<Value, (u8, String)> {
    request_with_query(method, path, body, options, &[])
}

pub(crate) fn request_with_query(
    method: &str,
    path: &[String],
    body: Value,
    options: &HashMap<String, String>,
    query: &[(&str, &str)],
) -> Result<Value, (u8, String)> {
    request_impl(method, path, Some(body), options, query, None)
}

/// Send an explicitly bodyless action; other owner calls retain JSON semantics.
pub(crate) fn request_without_body(
    method: &str,
    path: &[String],
    options: &HashMap<String, String>,
) -> Result<Value, (u8, String)> {
    request_impl(method, path, None, options, &[], None)
}

pub(crate) fn request_with_timeout(method: &str, path: &[String], body: Value, options: &HashMap<String, String>, timeout: Duration) -> Result<Value, (u8, String)> {
    request_impl(method, path, Some(body), options, &[], Some(timeout))
}

fn request_impl(
    method: &str,
    path: &[String],
    body: Option<Value>,
    options: &HashMap<String, String>,
    query: &[(&str, &str)],
    timeout_override: Option<Duration>,
) -> Result<Value, (u8, String)> {
    let mut url = crate::chat_commands::base_url(
        options.get("--data-dir").map(String::as_str),
        options.get("--base-url").map(String::as_str),
    )
    .map_err(|e| (2, e))?;
    url.path_segments_mut()
        .map_err(|_| (2, "invalid base URL".into()))?
        .pop_if_empty()
        .extend(["api", "v1"])
        .extend(path);
    if !query.is_empty() { url.query_pairs_mut().extend_pairs(query); }
    let token =
        crate::chat_commands::token_file(&options["--owner-token-file"]).map_err(|e| (1, e))?;
    let timeout = timeout_override.unwrap_or_else(|| Duration::from_secs(if method == "GET" { 30 } else { 310 }));
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(timeout)
        .build();
    let http = agent
        .request(method, url.as_str())
        .set("authorization", &format!("Bearer {token}"));
    let response = match body {
        Some(body) if method != "GET" => http.send_json(body),
        _ => http.call(),
    };
    match response {
        Ok(response) => {
            let status=response.status();
            if !(200..300).contains(&status) {
                return Err((1,format!("HTTP {status}: requestRejected")));
            }
            response.into_json().map_err(|_|(1,"invalid API response; inspect owner state before retrying an action".into()))
        },
        Err(ureq::Error::Status(code, response)) => {
            let value = response.into_json::<Value>().unwrap_or(Value::Null);
            let code_name = value["error"]["code"].as_str().filter(|code| code.len() <= 64 && code.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("requestRejected");
            Err((1, format!("HTTP {code}: {code_name}")))
        }
        Err(ureq::Error::Transport(error)) => Err((1,format!("HTTP transport failed ({}); action outcome is unknown. Inspect owner state before any retry.", transport_kind(&error)))),
    }
}

// Transport Display includes URLs and may include payload-derived error text.
// Only report fixed enum names, never the source's message or request URL.
fn transport_kind(error: &ureq::Transport) -> String {
    let mut result = format!("{:?}", error.kind());
    let mut source = std::error::Error::source(error);
    for _ in 0..8 {
        let Some(cause) = source else { break };
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            result.push_str(&format!("/{:?}", io.kind()));
            if let Some(code) = io.raw_os_error() {
                result.push_str(&format!("/os:{code}"));
            }
            break;
        }
        source = cause.source();
    }
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn pairing_activate_is_bodyless_and_incomplete_response_is_unknown() {
        use std::{io::{Read, Write}, net::TcpListener, thread, time::Duration};
        let dir = tempfile::tempdir().unwrap();
        let token = dir.path().join("token");
        let mut file = pharos_platform::create_private_file(&token).unwrap();
        file.write_all(b"synthetic-private-token").unwrap();
        drop(file);
        for (case, expected_success) in [(0, true), (1, true), (2, false), (3, false)] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut bytes = Vec::new();
                let mut buf = [0; 1024];
                let (header_end, length) = loop {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(pos) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..pos]).to_ascii_lowercase();
                        assert!(header.starts_with("post /api/v1/pairing/activate "));
                        assert!(header.contains("authorization: bearer "));
                        let length = header.lines().find_map(|line| line.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or(0);
                        break (pos + 4, length);
                    }
                };
                while bytes.len() < header_end + length {
                    let n = stream.read(&mut buf).unwrap(); assert!(n > 0); bytes.extend_from_slice(&buf[..n]);
                }
                assert_eq!(length, if case == 1 { 2 } else { 0 });
                assert_eq!(&bytes[header_end..], if case == 1 { &b"{}"[..] } else { &b""[..] });
                if case != 2 {
                    let response = if case == 3 { &b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\nConnection: close\r\n\r\n{}"[..] } else { &b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"[..] };
                    stream.write_all(response).unwrap();
                }
                drop(stream);
                listener.set_nonblocking(true).unwrap();
                thread::sleep(Duration::from_millis(100));
                assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
            });
            let mut opts = std::collections::HashMap::new();
            opts.insert("--base-url".into(), url);
            opts.insert("--owner-token-file".into(), token.to_string_lossy().into_owned());
            let path = vec!["pairing".into(), "activate".into()];
            let success = if case == 0 {
                crate::pairing_commands::run(vec!["activate".into(), "--base-url".into(), opts["--base-url"].clone(), "--owner-token-file".into(), opts["--owner-token-file"].clone()]) == std::process::ExitCode::SUCCESS
            } else if case == 1 {
                super::request("POST", &path, serde_json::json!({}), &opts).is_ok()
            } else {
                super::request_without_body("POST", &path, &opts).is_ok()
            };
            assert_eq!(success, expected_success);
            server.join().unwrap();
        }
    }

    #[test]
    fn socket_limits_allow_cli_deadlines() {
        use std::{net::{TcpListener, TcpStream}, time::Duration};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_peer, _) = listener.accept().unwrap();
        for seconds in [30, 310] {
            let timeout = Duration::from_secs(seconds) - Duration::from_micros(23);
            stream.set_read_timeout(Some(timeout)).unwrap_or_else(|e| panic!("read timeout {seconds}: {e:?}"));
            stream.set_write_timeout(Some(timeout)).unwrap_or_else(|e| panic!("write timeout {seconds}: {e:?}"));
        }
    }

    #[test]
    fn transport_diagnostics_keep_kind_and_discard_messages() {
        let error = ureq::Error::from(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "private payload and https://private.example/token",
        ));
        let ureq::Error::Transport(error) = error else { panic!("expected transport") };
        assert_eq!(super::transport_kind(&error), "Io/ConnectionReset");
    }
}
