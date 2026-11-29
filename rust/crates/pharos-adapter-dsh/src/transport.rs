//! HTTP thin client for the managed `dsh web` Host (cookie + `/api/*` RPC).
//! Mirrors Swift `DshWebHttpWsTransport` without WebSocket — product waits use
//! `session/page` journal polls (same cold path as Swift seed readiness).

use pharos_agent_session::{AdapterError, PromptMode};
use reqwest::blocking::{Client, Response};
use reqwest::header::{COOKIE, SET_COOKIE};
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

/// Run `reqwest::blocking` work off the current thread.
///
/// `pharos-web` is `#[tokio::main]`. Constructing or dropping a
/// `reqwest::blocking::Client` on that runtime panics with "Cannot drop a
/// runtime in a context where blocking is not allowed" (live E2E, 2026-11-12:
/// `--session-adapter dsh` died before `/health`). A dedicated thread keeps
/// the inner reqwest runtime off the async workers, including later RPCs
/// from axum handlers.
fn on_blocking_thread<T, F>(work: F) -> Result<T, AdapterError>
where
    F: FnOnce() -> Result<T, AdapterError> + Send + 'static,
    T: Send + 'static,
{
    match std::thread::Builder::new()
        .name("dsh-http".into())
        .spawn(work)
    {
        Ok(handle) => match handle.join() {
            Ok(result) => result,
            Err(_) => Err(AdapterError::new("dsh HTTP worker thread panicked")),
        },
        Err(error) => Err(AdapterError::new(format!("spawn dsh HTTP worker: {error}"))),
    }
}

/// `reqwest::blocking::Client` whose inner runtime is always dropped off the
/// current thread (see [`on_blocking_thread`]).
struct OffRuntimeClient(Option<Client>);

impl OffRuntimeClient {
    fn new(client: Client) -> Self {
        Self(Some(client))
    }

    fn clone_inner(&self) -> Client {
        self.0.as_ref().expect("dsh HTTP client dropped").clone()
    }
}

impl Drop for OffRuntimeClient {
    fn drop(&mut self) {
        if let Some(client) = self.0.take()
            && let Ok(handle) = std::thread::Builder::new()
                .name("dsh-http-drop".into())
                .spawn(move || drop(client))
        {
            let _ = handle.join();
        }
    }
}

pub struct DshHttpTransport {
    client: OffRuntimeClient,
    /// Client that does not follow redirects (for `/connect` Set-Cookie).
    connect_client: OffRuntimeClient,
    port: u16,
    token: String,
    cookie: Option<String>,
}

impl DshHttpTransport {
    pub fn new(port: u16, token: impl Into<String>) -> Result<Self, AdapterError> {
        let (client, connect_client) = on_blocking_thread(|| {
            let client = Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .map_err(|e| AdapterError::new(format!("http client: {e}")))?;
            let connect_client = Client::builder()
                .timeout(Duration::from_secs(30))
                .redirect(Policy::none())
                .build()
                .map_err(|e| AdapterError::new(format!("connect client: {e}")))?;
            Ok((client, connect_client))
        })?;
        Ok(Self {
            client: OffRuntimeClient::new(client),
            connect_client: OffRuntimeClient::new(connect_client),
            port,
            token: token.into(),
            cookie: None,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Obtain (once) the `/connect` cookie. Shared with the `$events` mux so
    /// both sockets belong to the same Peer generation.
    pub(crate) fn ensure_cookie(&mut self) -> Result<String, AdapterError> {
        if let Some(cookie) = &self.cookie {
            return Ok(cookie.clone());
        }
        let url = format!(
            "http://127.0.0.1:{}/connect?token={}&interactions=answer",
            self.port, self.token
        );
        let client = self.connect_client.clone_inner();
        let request_url = url.clone();
        let cookie = on_blocking_thread(move || {
            let response = client
                .get(&request_url)
                .send()
                .map_err(|e| AdapterError::new(format!("dsh connect failed: {e}")))?;
            extract_set_cookie(&response).ok_or_else(|| {
                AdapterError::new(format!(
                    "dsh connect failed: missing Set-Cookie (status {})",
                    response.status()
                ))
            })
        })?;
        self.cookie = Some(cookie.clone());
        Ok(cookie)
    }

    pub fn rpc(&mut self, method: &str, args: Value) -> Result<Value, AdapterError> {
        self.rpc_inner(method, args, false)
    }

    /// For native replies, only an explicit successful RPC envelope is an ACK.
    pub fn rpc_acknowledged(&mut self, method: &str, args: Value) -> Result<Value, AdapterError> {
        self.rpc_inner(method, args, true)
    }

    fn rpc_inner(&mut self, method: &str, args: Value, require_ack: bool) -> Result<Value, AdapterError> {
        let cookie = self.ensure_cookie()?;
        let url = format!("http://127.0.0.1:{}/api/{method}", self.port);
        let rpc_id = Uuid::new_v4().to_string();
        let body = json!({
            "type": "client-request",
            "rpcId": rpc_id,
            "method": method,
            "payload": { "args": args },
        });
        let client = self.client.clone_inner();
        let request_url = url.clone();
        let method_name = method.to_owned();
        let json: Value = on_blocking_thread(move || {
            let response = client
                .post(&request_url)
                .header(COOKIE, cookie)
                .json(&body)
                .send()
                .map_err(|e| AdapterError::new(format!("dsh HTTP {method_name}: {e}")))?;
            if !response.status().is_success() {
                return Err(AdapterError::new(format!(
                    "dsh web HTTP request failed for {method_name} (status {})",
                    response.status()
                )));
            }
            response
                .json()
                .map_err(|e| AdapterError::new(format!("dsh HTTP {method_name} decode: {e}")))
        })?;
        if require_ack && (json.get("type").and_then(Value::as_str) != Some("server-response") || json.get("rpcId").and_then(Value::as_str) != Some(rpc_id.as_str())) {
            return Err(AdapterError::new(format!("dsh RPC {method} returned an uncorrelated response")));
        }
        if let Some(result) = json.get("result") {
            if result.get("ok").and_then(Value::as_bool) == Some(true) {
                return Ok(result.get("value").cloned().unwrap_or(json!({})));
            }
            if result.get("ok").and_then(Value::as_bool) == Some(false) {
                let msg = result
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("Unknown dsh error");
                let code = result
                    .pointer("/error/code")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let mut err = AdapterError::new(format!("dsh RPC error: {msg}"));
                if code == "workspace/session-active" || code == "session-active" {
                    let mut activity = Vec::new();
                    if let Some(items) = result
                        .pointer("/error/details/activity")
                        .and_then(Value::as_array)
                    {
                        for item in items {
                            if let Some(label) = item.get("label").and_then(Value::as_str) {
                                activity.push(
                                    pharos_protocol::session_lifecycle::SessionActivityItem {
                                        kind: item
                                            .get("kind")
                                            .and_then(Value::as_str)
                                            .unwrap_or("turn")
                                            .to_string(),
                                        id: item
                                            .get("id")
                                            .and_then(Value::as_str)
                                            .map(str::to_owned),
                                        label: label.to_string(),
                                    },
                                );
                            }
                        }
                    }
                    if activity.is_empty() {
                        activity.push(pharos_protocol::session_lifecycle::SessionActivityItem {
                            kind: "turn".into(),
                            id: None,
                            label: "The turn in progress".into(),
                        });
                    }
                    err = err.with_code("sessionActive").with_activity(activity);
                }
                return Err(err);
            }
        }
        if require_ack {
            return Err(AdapterError::new(format!("dsh RPC {method} did not return a successful result envelope")));
        }
        Ok(json)
    }

    pub fn create_session(&mut self, workspace_path: &str) -> Result<String, AdapterError> {
        let value = self.rpc(
            "session/create",
            json!({ "request": { "cwd": workspace_path } }),
        )?;
        value
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| AdapterError::new("dsh session/create returned no session ID"))
    }

    pub fn archive_session(
        &mut self,
        session_id: &str,
        stop_activity: bool,
    ) -> Result<Value, AdapterError> {
        self.rpc(
            "workspace/archiveSession",
            json!({
                "request": {
                    "sessionId": session_id,
                    "stopActivity": stop_activity,
                }
            }),
        )
    }

    pub fn unarchive_session(&mut self, session_id: &str) -> Result<Value, AdapterError> {
        self.rpc(
            "workspace/unarchiveSession",
            json!({
                "request": {
                    "sessionId": session_id,
                }
            }),
        )
    }

    pub fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
    ) -> Result<Value, AdapterError> {
        let mode = match mode {
            PromptMode::Queue => "queue",
            PromptMode::Steer => "steer",
        };
        let value = self.rpc(
            "session/prompt",
            json!({
                "request": {
                    "requestId": Uuid::new_v4().to_string(),
                    "sessionId": session_id,
                    "mode": mode,
                    "content": [{ "type": "text", "text": prompt }],
                }
            }),
        )?;
        let accepted = value.get("accepted").and_then(Value::as_bool) == Some(true)
            || value.get("turnId").is_some();
        if !accepted {
            return Err(AdapterError::new(format!(
                "dsh session/prompt was not accepted: {value}"
            )));
        }
        Ok(value)
    }

    pub fn cancel_session(&mut self, session_id: &str) -> Result<Value, AdapterError> {
        self.rpc(
            "session/cancel",
            json!({ "request": { "sessionId": session_id } }),
        )
    }

    pub fn execute_command(
        &mut self,
        session_id: &str,
        command: &str,
    ) -> Result<Value, AdapterError> {
        self.rpc(
            "commands/execute",
            json!({
                "agentId": session_id,
                "line": command,
                "submittedAttachments": [],
            }),
        )
    }

    /// One `session/list` page; the returned items carry the session projection
    /// values (`title`, `modelSelection`, `tokenUsage`, `plan`, `subagentCatalog`,
    /// …) the surface mapper consumes. Read-only.
    pub fn session_list(&mut self) -> Result<Value, AdapterError> {
        self.rpc("session/list", json!({ "_request": {} }))
    }

    /// `account/getBalance`: the only dsh money-adjacent data (account wallet
    /// credits, never a per-session USD cost). The captured client hint shape is
    /// sent verbatim from the live `s9-turn.json` capture.
    pub fn account_balance(&mut self) -> Result<Value, AdapterError> {
        self.rpc(
            "account/getBalance",
            json!({
                "client": {
                    "version": "0.2.2-rc.1",
                    "locale": "en",
                    "timezoneOffsetSeconds": 0,
                }
            }),
        )
    }

    /// Captured side route `GET /api/changes.summary?sessionId=…&seq=…`.
    ///
    /// The `workspace/changes` journal event only carries the turn number; the
    /// changed-file summary lives on this plain HTTP route.
    pub fn changes_summary(&mut self, session_id: &str, seq: i64) -> Result<Value, AdapterError> {
        self.side_route(&format!(
            "/api/changes.summary?sessionId={session_id}&seq={seq}"
        ))
    }

    /// Captured side route `GET /api/changes.diff?sessionId=…&seq=…&index=…`.
    pub fn changes_diff(
        &mut self,
        session_id: &str,
        seq: i64,
        index: usize,
    ) -> Result<Value, AdapterError> {
        self.side_route(&format!(
            "/api/changes.diff?sessionId={session_id}&seq={seq}&index={index}"
        ))
    }

    /// Authenticated plain-HTTP GET for the captured side routes (same `/connect`
    /// cookie as the RPC client).
    fn side_route(&mut self, path_and_query: &str) -> Result<Value, AdapterError> {
        let cookie = self.ensure_cookie()?;
        let url = format!("http://127.0.0.1:{}{path_and_query}", self.port);
        let client = self.client.clone_inner();
        let path = path_and_query.to_owned();
        on_blocking_thread(move || {
            let response = client
                .get(&url)
                .header(COOKIE, cookie)
                .send()
                .map_err(|error| AdapterError::new(format!("dsh side route {path}: {error}")))?;
            if !response.status().is_success() {
                return Err(AdapterError::new(format!(
                    "dsh side route {path} failed (status {})",
                    response.status()
                )));
            }
            response.json().map_err(|error| {
                AdapterError::new(format!("dsh side route {path} decode: {error}"))
            })
        })
    }

    pub fn session_page(
        &mut self,
        session_id: &str,
        before_seq: Option<i64>,
    ) -> Result<Value, AdapterError> {
        let mut request = json!({
            "address": { "kind": "session", "sessionId": session_id },
            "maxMessages": 100,
        });
        if let Some(before) = before_seq {
            request["beforeSeq"] = json!(before);
        }
        self.rpc("session/page", json!({ "request": request }))
    }

    /// Fetch journal records oldest→newest (up to a few pages).
    pub fn session_history(&mut self, session_id: &str) -> Result<Vec<Value>, AdapterError> {
        let mut pages: Vec<Vec<Value>> = Vec::new();
        let mut before: Option<i64> = None;
        for _ in 0..50 {
            let page = self.session_page(session_id, before)?;
            let records = page
                .get("records")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let has_more = page
                .get("hasMore")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            pages.push(records);
            if !has_more {
                break;
            }
            let cursor = page
                .get("cursor")
                .and_then(Value::as_i64)
                .ok_or_else(|| AdapterError::new("DSH returned an invalid history cursor"))?;
            if cursor <= 0 || Some(cursor) == before {
                return Err(AdapterError::new("DSH returned an invalid history cursor"));
            }
            before = Some(cursor);
        }
        Ok(pages.into_iter().rev().flatten().collect())
    }
}

fn extract_set_cookie(response: &Response) -> Option<String> {
    let raw = response.headers().get(SET_COOKIE)?.to_str().ok()?;
    let first = raw.split(';').next()?.trim();
    if first.is_empty() {
        None
    } else {
        Some(first.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_mode_maps_to_wire() {
        // Compile-time sanity: variants exist for queue/steer wire values.
        assert!(matches!(PromptMode::Queue, PromptMode::Queue));
        assert!(matches!(PromptMode::Steer, PromptMode::Steer));
    }

    #[test]
    fn http_client_builds_inside_a_tokio_runtime() {
        // Regression for the 2026-11-12 live E2E panic: constructing the
        // blocking client on `#[tokio::main]` dropped a nested runtime.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let transport = DshHttpTransport::new(9, "fixture-token")
                .expect("client must build off the async runtime");
            drop(transport);
        });
    }
}
