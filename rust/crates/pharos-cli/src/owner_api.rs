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
    let timeout = if method == "GET" { 30 } else { 310 };
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(timeout))
        .build();
    let http = agent
        .request(method, url.as_str())
        .set("authorization", &format!("Bearer {token}"));
    let response = if method == "GET" {
        http.call()
    } else {
        http.send_json(body)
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
