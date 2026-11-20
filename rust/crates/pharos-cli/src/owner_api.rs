//! Existing owner API policy shared by Session and pairing CLI commands.
use serde_json::Value;
use std::{collections::HashMap, time::Duration};
pub(crate) fn request(
    method: &str,
    path: &[String],
    body: Value,
    options: &HashMap<String, String>,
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
        Err(_) => Err((1,"HTTP transport failed; action outcome is unknown. Inspect owner state before any retry.".into())),
    }
}
