//! OpenCode v2 HTTP SessionAdapter, backed by a Pharos-owned lazy tmux worker.
//! A successful prompt POST only admits input. Turn completion is taken from
//! the provider event stream, never inferred from an HTTP status.
use pharos_agent_session::http_host::{AcquireError, HttpServerManager};
use pharos_agent_session::http_worker::{
    HealthProtocol, PrivateEndpoint, TmuxBackend, WorkerSpec, runtime_state_dir,
};
use pharos_agent_session::{
    AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome, TurnStatus,
};
use pharos_api::{AdapterManifest, NativeQuestionRequest};
use pharos_protocol::AdapterKind;
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

struct BlockingClient(Option<Client>);
impl BlockingClient {
    fn inner(&self) -> &Client {
        self.0.as_ref().expect("HTTP client")
    }
}
impl Drop for BlockingClient {
    fn drop(&mut self) {
        if let Some(client) = self.0.take() {
            let _ = std::thread::spawn(move || drop(client)).join();
        }
    }
}
struct Connection {
    endpoint: PrivateEndpoint,
    client: BlockingClient,
    events: Receiver<Value>,
    stream_dead: bool,
}
struct Active {
    turn_id: String,
    inbox_id: String,
    delivered: bool,
    text: String,
    status: TurnStatus,
}

pub struct OpenCodeHttpAdapter {
    backend: TmuxBackend,
    manager: HttpServerManager,
    connection: Option<Connection>,
    sessions: HashMap<String, String>,
    active: HashMap<String, Active>,
    finished: HashMap<String, Vec<TurnOutcome>>,
    pending: Vec<NativeQuestionRequest>,
    seen_permissions: HashSet<String>,
    withdrawn: Vec<String>,
}
impl OpenCodeHttpAdapter {
    pub fn connect(data_dir: &Path) -> Result<Self, AdapterError> {
        let executable =
            super::opencode_adapter::resolve_opencode_executable().map_err(AdapterError::new)?;
        let version = std::process::Command::new(&executable)
            .arg("--version")
            .output()
            .map_err(|_| AdapterError::new("cannot inspect OpenCode version"))?;
        let version = String::from_utf8_lossy(&version.stdout);
        let version = version
            .split_whitespace()
            .last()
            .unwrap_or("")
            .trim_start_matches('v');
        let major = version
            .split('.')
            .next()
            .and_then(|n| n.parse::<u64>().ok());
        if !version.chars().all(|c| c.is_ascii_digit() || c == '.') || major != Some(2) {
            return Err(AdapterError::new("OpenCode HTTP adapter currently requires a verified 2.x CLI; use the optional ACP path for other versions").with_code("unsupportedOperation"));
        }
        let root = runtime_state_dir(data_dir, "opencode", "default")
            .map_err(|_| AdapterError::new("cannot create private OpenCode runtime"))?;
        let backend = TmuxBackend {
            worker_executable: std::env::current_exe()
                .map_err(|_| AdapterError::new("cannot find Pharos worker"))?,
            spec: WorkerSpec {
                instance: "opencode:default".into(),
                state_dir: root.clone(),
                executable,
                arguments: vec![
                    "serve".into(),
                    "--hostname".into(),
                    "127.0.0.1".into(),
                    "--port".into(),
                    "{port}".into(),
                ],
                working_dir: data_dir.to_owned(),
                isolated_home: None,
                env_aliases: Vec::new(),
                protocol: HealthProtocol::JsonBasic {
                    path: "/api/info".into(),
                    password_env: "OPENCODE_PASSWORD".into(),
                    username: "opencode".into(),
                },
            },
        };
        Ok(Self {
            backend,
            manager: HttpServerManager::new(&root),
            connection: None,
            sessions: HashMap::new(),
            active: HashMap::new(),
            finished: HashMap::new(),
            pending: Vec::new(),
            seen_permissions: HashSet::new(),
            withdrawn: Vec::new(),
        })
    }

    fn ensure_connection(&mut self) -> Result<(), AdapterError> {
        let deadline = Instant::now() + Duration::from_secs(25);
        let endpoint = loop {
            match self.manager.acquire(&self.backend) {
                Ok((_, endpoint)) => break endpoint,
                Err(AcquireError::Unhealthy(_)) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(250))
                }
                Err(_) => return Err(AdapterError::new("managed OpenCode server unavailable")),
            }
        };
        if self
            .connection
            .as_ref()
            .is_some_and(|c| c.endpoint.identity == endpoint.identity && !c.stream_dead)
        {
            return Ok(());
        }
        // A changed event generation leaves all previously submitted turns unknown.
        if !self.active.is_empty() {
            return Err(AdapterError::new(
                "OpenCode connection changed during an active turn",
            ));
        }
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| AdapterError::new("cannot create OpenCode client"))?;
        let stream_client = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| AdapterError::new("cannot create OpenCode event client"))?;
        let address = format!("http://127.0.0.1:{}/api/event", endpoint.identity.port);
        let credential = endpoint.credential.clone();
        let (events_tx, events_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("opencode-http-events".into())
            .spawn(move || {
                let response = stream_client
                    .get(address)
                    .basic_auth("opencode", Some(credential))
                    .header(reqwest::header::ACCEPT, "text/event-stream")
                    .send();
                let Ok(response) = response else {
                    let _ = ready_tx.send(false);
                    return;
                };
                if !response.status().is_success() {
                    let _ = ready_tx.send(false);
                    return;
                }
                let _ = ready_tx.send(true);
                for line in BufReader::new(response).lines().map_while(Result::ok) {
                    if let Some(data) = line.strip_prefix("data:")
                        && let Ok(event) = serde_json::from_str::<Value>(data.trim())
                        && events_tx.send(event).is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|_| AdapterError::new("cannot start OpenCode event reader"))?;
        if ready_rx.recv_timeout(Duration::from_secs(7)).ok() != Some(true) {
            return Err(AdapterError::new("OpenCode event stream unavailable"));
        }
        self.connection = Some(Connection {
            endpoint,
            client: BlockingClient(Some(client)),
            events: events_rx,
            stream_dead: false,
        });
        Ok(())
    }
    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, AdapterError> {
        let conn = self
            .connection
            .as_ref()
            .ok_or_else(|| AdapterError::new("OpenCode server not connected"))?;
        let url = format!("http://127.0.0.1:{}{path}", conn.endpoint.identity.port);
        let mut request = conn
            .client
            .inner()
            .request(method, url)
            .basic_auth("opencode", Some(&conn.endpoint.credential));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .map_err(|_| AdapterError::new("OpenCode HTTP request failed"))?;
        if !response.status().is_success() {
            return Err(AdapterError::new(format!(
                "OpenCode HTTP request returned status {}",
                response.status()
            )));
        }
        if response.status() == reqwest::StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        response
            .json()
            .map_err(|_| AdapterError::new("OpenCode returned invalid JSON"))
    }
    fn drain_events(&mut self) {
        loop {
            let event = match self.connection.as_mut().map(|conn| conn.events.try_recv()) {
                Some(Ok(event)) => event,
                Some(Err(TryRecvError::Disconnected)) => {
                    if let Some(conn) = self.connection.as_mut()
                        && !conn.stream_dead
                    {
                        conn.stream_dead = true;
                        self.withdrawn.extend(
                            self.seen_permissions
                                .drain()
                                .map(|id| id.strip_prefix("form:").unwrap_or(&id).to_owned()),
                        );
                    }
                    break;
                }
                _ => break,
            };
            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
            let data = event.get("data").cloned().unwrap_or(Value::Null);
            if kind == "form.created"
                && let Some(form) = data.get("form")
                && let (Some(sid), Some(id), Some(fields)) = (
                    form.get("sessionID").and_then(Value::as_str),
                    form.get("id").and_then(Value::as_str),
                    form.get("fields").and_then(Value::as_array),
                )
                && self.sessions.contains_key(sid)
                && self.seen_permissions.insert(format!("form:{id}"))
            {
                let mut properties = serde_json::Map::new();
                for field in fields {
                    let (Some(key), Some(kind)) = (
                        field.get("key").and_then(Value::as_str),
                        field.get("type").and_then(Value::as_str),
                    ) else {
                        continue;
                    };
                    let mut property = json!({"type":kind,"title":field.get("description").or_else(||field.get("title")).and_then(Value::as_str).unwrap_or(key)});
                    if let Some(options) = field.get("options").and_then(Value::as_array) {
                        let values: Vec<Value> = options
                            .iter()
                            .filter_map(|option| option.get("value").cloned())
                            .collect();
                        if !values.is_empty() {
                            property["enum"] = json!(values);
                        }
                    }
                    properties.insert(key.to_owned(), property);
                }
                if !properties.is_empty() {
                    let required: Vec<String> = properties.keys().cloned().collect();
                    self.pending.push(NativeQuestionRequest {
                        native_id: json!(id), method: "elicitation/create".into(), session_id: sid.into(),
                        payload: json!({"sessionId":sid,"mode":"form","message":form.get("title"),"requestedSchema":{"type":"object","properties":properties,"required":required}}),
                    });
                }
            }
            let Some(sid) = data.get("sessionID").and_then(Value::as_str) else {
                continue;
            };
            if kind == "permission.asked"
                && self.sessions.contains_key(sid)
                && let Some(id) = data.get("id").and_then(Value::as_str)
                && self.seen_permissions.insert(id.to_owned())
            {
                let payload = json!({"sessionId":sid,"toolCall":{"title":data.get("action"),"rawInput":data.get("resources")},"options":[{"optionId":"once","kind":"allow_once"},{"optionId":"always","kind":"allow_always"},{"optionId":"reject","kind":"reject_once"}]});
                self.pending.push(NativeQuestionRequest {
                    native_id: json!(id),
                    method: "session/request_permission".into(),
                    payload,
                    session_id: sid.into(),
                });
            }
            let Some(active) = self.active.get_mut(sid) else {
                continue;
            };
            if kind == "session.inbox.delivered"
                && data.get("inboxID").and_then(Value::as_str) == Some(&active.inbox_id)
            {
                active.delivered = true;
            }
            if !active.delivered {
                continue;
            }
            match kind {
                "session.text.delta" => {
                    if let Some(delta) = data.get("delta").and_then(Value::as_str) {
                        active.text.push_str(delta);
                    }
                }
                "session.execution.succeeded" => active.status = TurnStatus::Completed,
                "session.execution.failed" => active.status = TurnStatus::Failed,
                "session.execution.interrupted" | "session.execution.cancelled" => {
                    active.status = TurnStatus::Interrupted
                }
                _ => {}
            }
        }
    }
}
impl SessionAdapter for OpenCodeHttpAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::OpenCode
    }
    fn manifest(&self) -> AdapterManifest {
        AdapterManifest {
            id: "pharos.opencode-http".into(),
            kind: self.kind(),
            capabilities: vec![
                "session.list".into(),
                "message.send".into(),
                "session.observe".into(),
                "turn.interrupt".into(),
            ],
        }
    }
    fn is_disconnected(&mut self, _session_id: &str) -> bool {
        self.drain_events();
        match (&self.connection, self.backend.connect()) {
            (Some(conn), Ok(endpoint)) => {
                conn.stream_dead || conn.endpoint.identity != endpoint.identity
            }
            _ => true,
        }
    }
    fn start_session(
        &mut self,
        request: StartSessionRequest,
    ) -> Result<StartedSession, AdapterError> {
        self.ensure_connection()?;
        let mut body = json!({"location":{"directory":request.workspace_path}});
        if let Some(model) = request.model {
            let (provider, id) = model
                .split_once('/')
                .filter(|(provider, id)| !provider.is_empty() && !id.is_empty())
                .ok_or_else(|| AdapterError::new("OpenCode model must be provider/model"))?;
            body["model"] = json!({"providerID":provider,"id":id});
        }
        let response = self.request(reqwest::Method::POST, "/api/session", Some(body))?;
        let data = response.get("data").unwrap_or(&response);
        let id = data
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::new("OpenCode session create omitted id"))?
            .to_owned();
        let cwd = data
            .pointer("/location/directory")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::new("OpenCode session create omitted directory"))?
            .to_owned();
        if Path::new(&cwd) != Path::new(&request.workspace_path) {
            return Err(AdapterError::new(
                "OpenCode created a session in the wrong workspace",
            ));
        }
        self.sessions.insert(id.clone(), cwd);
        Ok(StartedSession {
            session_id: id.clone(),
            vendor_thread_id: id,
        })
    }
    fn supports_resume(&self) -> bool {
        true
    }
    fn resume_session(
        &mut self,
        request: StartSessionRequest,
        vendor_session_id: &str,
    ) -> Result<StartedSession, AdapterError> {
        self.active.remove(vendor_session_id);
        self.ensure_connection()?;
        let response = self.request(
            reqwest::Method::GET,
            &format!("/api/session/{vendor_session_id}"),
            None,
        )?;
        let data = response.get("data").unwrap_or(&response);
        let cwd = data
            .pointer("/location/directory")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::new("OpenCode resume omitted workspace"))?;
        if Path::new(cwd) != Path::new(&request.workspace_path) {
            return Err(AdapterError::new(
                "OpenCode session workspace differs from Pharos; verify the original directory before resuming",
            ));
        }
        self.sessions
            .insert(vendor_session_id.to_owned(), cwd.to_owned());
        Ok(StartedSession {
            session_id: vendor_session_id.into(),
            vendor_thread_id: vendor_session_id.into(),
        })
    }
    fn send_prompt(
        &mut self,
        session_id: &str,
        prompt: &str,
        mode: PromptMode,
    ) -> Result<StartedTurn, AdapterError> {
        if mode == PromptMode::Steer {
            return Err(
                AdapterError::new("OpenCode HTTP steer has not been verified")
                    .with_code("unsupportedOperation")
                    .with_pre_send(true),
            );
        }
        if !self.sessions.contains_key(session_id) {
            return Err(AdapterError::new("unknown OpenCode session").with_pre_send(true));
        }
        if self.active.contains_key(session_id) {
            return Err(
                AdapterError::new("OpenCode session already has an active turn")
                    .with_pre_send(true),
            );
        }
        if self.is_disconnected(session_id) {
            return Err(AdapterError::new("OpenCode connection is unavailable").with_pre_send(true));
        }
        let response = self.request(
            reqwest::Method::POST,
            &format!("/api/session/{session_id}/prompt"),
            Some(json!({"text":prompt})),
        )?;
        let data = response.get("data").unwrap_or(&response);
        let inbox = data
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::new("OpenCode prompt response omitted input id"))?;
        let turn_id = format!("opencode-http-turn-{}", uuid::Uuid::new_v4());
        self.active.insert(
            session_id.into(),
            Active {
                turn_id: turn_id.clone(),
                inbox_id: inbox.into(),
                delivered: false,
                text: String::new(),
                status: TurnStatus::InProgress,
            },
        );
        Ok(StartedTurn {
            session_id: session_id.into(),
            turn_id,
        })
    }
    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        self.request(
            reqwest::Method::POST,
            &format!("/api/session/{session_id}/interrupt"),
            Some(json!({})),
        )?;
        Ok(InterruptOutcome {
            session_id: session_id.into(),
            turn_id: self.active.get(session_id).map(|a| a.turn_id.clone()),
            turn_status: None,
        })
    }
    fn wait_turn(
        &mut self,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> Result<TurnOutcome, AdapterError> {
        let deadline = Instant::now() + timeout;
        loop {
            self.drain_events();
            let active = self
                .active
                .get(session_id)
                .ok_or_else(|| AdapterError::new("no active OpenCode turn"))?;
            if active.turn_id != turn_id {
                return Err(AdapterError::new("OpenCode turn identity mismatch"));
            }
            if active.status.is_terminal() {
                let active = self.active.remove(session_id).expect("active turn");
                let outcome = TurnOutcome {
                    turn_id: active.turn_id,
                    status: active.status,
                    raw_status: format!("{:?}", active.status),
                    assistant_text: active.text,
                    vendor_error: None,
                    parts: Vec::new(),
                };
                self.finished
                    .entry(session_id.into())
                    .or_default()
                    .push(outcome.clone());
                return Ok(outcome);
            }
            if self.connection.as_ref().is_none_or(|c| c.stream_dead) {
                return Err(AdapterError::new(
                    "OpenCode event stream disconnected; turn outcome unknown",
                ));
            }
            if Instant::now() >= deadline {
                return Err(AdapterError::new("timed out waiting for OpenCode turn"));
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    fn peek_turn(&mut self, session_id: &str) -> Option<TurnOutcome> {
        self.drain_events();
        let active = self.active.get(session_id)?;
        Some(TurnOutcome {
            turn_id: active.turn_id.clone(),
            status: active.status,
            raw_status: "inProgress".into(),
            assistant_text: active.text.clone(),
            vendor_error: None,
            parts: Vec::new(),
        })
    }
    fn read_turns(&mut self, session_id: &str) -> Result<Vec<TurnOutcome>, AdapterError> {
        Ok(self.finished.get(session_id).cloned().unwrap_or_default())
    }
    fn take_native_questions(&mut self) -> Vec<NativeQuestionRequest> {
        self.drain_events();
        std::mem::take(&mut self.pending)
    }
    fn take_withdrawn_native(&mut self) -> Vec<String> {
        self.drain_events();
        std::mem::take(&mut self.withdrawn)
    }
    fn respond_native_question(
        &mut self,
        request: &NativeQuestionRequest,
        reply: Value,
    ) -> Result<(), AdapterError> {
        let id = request
            .native_id
            .as_str()
            .ok_or_else(|| AdapterError::new("invalid OpenCode permission id"))?;
        if request.method == "elicitation/create" {
            let result = reply.get("result").unwrap_or(&reply);
            if result.get("action").and_then(Value::as_str) != Some("accept") {
                self.request(
                    reqwest::Method::DELETE,
                    &format!("/api/session/{}/form/{id}", request.session_id),
                    None,
                )?;
                self.seen_permissions.remove(&format!("form:{id}"));
                return Ok(());
            }
            let answer = result
                .get("content")
                .cloned()
                .ok_or_else(|| AdapterError::new("missing OpenCode form answer"))?;
            self.request(
                reqwest::Method::POST,
                &format!("/api/session/{}/form/{id}/reply", request.session_id),
                Some(json!({"answer":answer})),
            )?;
            self.seen_permissions.remove(&format!("form:{id}"));
            return Ok(());
        }
        let decision = match reply.pointer("/outcome/optionId").and_then(Value::as_str) {
            Some("once") => "once",
            Some("always") => "always",
            Some("reject") | None => "reject",
            _ => {
                return Err(AdapterError::new(
                    "unsupported OpenCode permission decision",
                ));
            }
        };
        self.request(
            reqwest::Method::POST,
            &format!("/api/session/{}/permission/{id}/reply", request.session_id),
            Some(json!({"decision":decision})),
        )?;
        self.seen_permissions.remove(id);
        Ok(())
    }
    fn close(&mut self) {
        self.connection = None;
        self.active.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pharos_agent_session::http_host::ServerIdentity;
    use std::path::PathBuf;

    #[test]
    fn stream_loss_withdraws_both_permission_and_form_without_claiming_a_decision() {
        let root = PathBuf::from("/tmp/pharos-opencode-adapter-unit-only");
        let (sender, events) = mpsc::channel();
        sender.send(json!({"type":"permission.asked","data":{"sessionID":"s","id":"p","action":"shell"}})).unwrap();
        sender.send(json!({"type":"form.created","data":{"form":{"sessionID":"s","id":"f","title":"Choice","fields":[{"key":"q0","type":"string","options":[{"value":"Red"},{"value":"Blue"}]}]}}})).unwrap();
        drop(sender);
        let mut adapter = OpenCodeHttpAdapter {
            backend: TmuxBackend {
                worker_executable: root.clone(),
                spec: WorkerSpec {
                    instance: "test".into(),
                    state_dir: root.clone(),
                    executable: root.clone(),
                    arguments: vec![],
                    working_dir: root.clone(),
                    isolated_home: None,
                    env_aliases: vec![],
                    protocol: HealthProtocol::JsonBasic {
                        path: "/api/info".into(),
                        password_env: "OPENCODE_PASSWORD".into(),
                        username: "opencode".into(),
                    },
                },
            },
            manager: HttpServerManager::new(&root),
            connection: Some(Connection {
                endpoint: PrivateEndpoint {
                    identity: ServerIdentity {
                        instance: "test".into(),
                        worker_pid: 1,
                        worker_started: "test".into(),
                        server_pid: 2,
                        server_started: "test".into(),
                        port: 40000,
                        tmux_socket: root.clone(),
                    },
                    credential: String::new(),
                },
                client: BlockingClient(Some(Client::new())),
                events,
                stream_dead: false,
            }),
            sessions: HashMap::from([("s".into(), "/work".into())]),
            active: HashMap::new(),
            finished: HashMap::new(),
            pending: vec![],
            seen_permissions: HashSet::new(),
            withdrawn: vec![],
        };
        let pending = adapter.take_native_questions();
        assert_eq!(pending.len(), 2);
        assert!(pending.iter().any(|q| {
            q.method == "elicitation/create"
                && q.payload
                    .pointer("/requestedSchema/properties/q0/enum")
                    .is_some()
        }));
        let mut withdrawn = adapter.take_withdrawn_native();
        withdrawn.sort();
        assert_eq!(withdrawn, ["f", "p"]);
        assert!(adapter.take_withdrawn_native().is_empty());
    }
}
