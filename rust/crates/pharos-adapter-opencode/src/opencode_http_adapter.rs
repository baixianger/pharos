//! OpenCode 1.x/2.x HTTP SessionAdapter with a Pharos-owned lazy child.
//! A successful prompt POST only admits input. Turn completion is taken from
//! the provider event stream, never inferred from an HTTP status.
use pharos_agent_session::http_host::{AcquireError, HttpServerManager};
use pharos_agent_session::http_worker::{
    HealthProtocol, ManagedBackend, PrivateEndpoint, WorkerSpec, runtime_state_dir,
};
use pharos_agent_session::{
    AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest,
    StartedSession, StartedTurn, TurnOutcome, TurnStatus,
};
use pharos_api::{AdapterManifest, NativeQuestionRequest, TurnPart, ToolCallStatus};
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
    cancel_requested: bool,
    idle_after_cancel: bool,
    text: String,
    status: TurnStatus,
    assistant_ids: HashSet<String>,
    parts: std::collections::BTreeMap<String, String>,
    error: Option<String>,
    projection: Projection,
}

#[derive(Default)]
struct Projection { parts: Vec<TurnPart>, keys: HashMap<String, usize> }
impl Projection {
    fn set(&mut self, key: String, part: TurnPart) {
        if let Some(index) = self.keys.get(&key) { self.parts[*index] = part; }
        else { self.keys.insert(key, self.parts.len()); self.parts.push(part); }
    }
    fn event(&mut self, kind: &str, data: &Value) {
        let Some(mid) = data["assistantMessageID"].as_str() else { return };
        let ordinal = data["ordinal"].as_u64().unwrap_or(0);
        if kind == "session.text.delta" || kind == "session.reasoning.delta" {
            let terminal_kind = if kind == "session.text.delta" { "session.text.ended" } else { "session.reasoning.ended" };
            let key = format!("{mid}:{terminal_kind}:{ordinal}");
            if let Some(delta) = data["delta"].as_str() {
                if let Some(index) = self.keys.get(&key).copied() {
                    match &mut self.parts[index] { TurnPart::Text { text } | TurnPart::Reasoning { text, .. } => text.push_str(delta), _ => {} }
                } else {
                    let part = if kind == "session.text.delta" { TurnPart::Text { text:delta.into() } } else { TurnPart::Reasoning { text:delta.into(), summary:None } };
                    self.set(key, part);
                }
            }
        }
        if kind == "session.text.ended" || kind == "session.reasoning.ended" {
            if let Some(text) = data["text"].as_str() {
                let part = if kind == "session.text.ended" { TurnPart::Text { text: text.into() } } else { TurnPart::Reasoning { text: text.into(), summary: None } };
                self.set(format!("{mid}:{kind}:{ordinal}"), part);
            }
        }
        if kind == "session.step.ended" {
            let t = &data["tokens"];
            if t.is_object() { self.set(format!("{mid}:usage"), TurnPart::Usage { input_tokens:t["input"].as_u64(), output_tokens:t["output"].as_u64(), cached_input_tokens:t["cache"]["read"].as_u64(), reasoning_tokens:t["reasoning"].as_u64(), context_window:None, used_tokens:None, provider:None, model:None }); }
        }
        if !kind.starts_with("session.tool.") { return; }
        let Some(id) = data["id"].as_str() else { return };
        let key = format!("{mid}:tool:{id}");
        if kind == "session.tool.input.started" {
            if let Some(name) = data["name"].as_str() { self.set(key, TurnPart::ToolCall { call_id: id.into(), name:name.into(), status:ToolCallStatus::Preparing, input:None, output:None, exit_code:None, diff:None, error:None, meta:None, subagent:None }); }
            return;
        }
        let Some(index) = self.keys.get(&key).copied() else { return };
        if let TurnPart::ToolCall { status, input, output, error, .. } = &mut self.parts[index] {
            match kind {
                "session.tool.input.ended" => *input = data["text"].as_str().map(str::to_owned),
                "session.tool.called" => { *input = data.get("input").map(Value::to_string); *status = ToolCallStatus::Running; },
                "session.tool.success" => { *status = ToolCallStatus::Completed; *output = data.get("content").map(Value::to_string); },
                "session.tool.failed" => { *status = ToolCallStatus::Failed; *error = data.get("error").map(Value::to_string); },
                _ => {}
            }
        }
    }
}

pub struct OpenCodeHttpAdapter {
    v1: bool,
    backend: ManagedBackend,
    manager: HttpServerManager,
    connection: Option<Connection>,
    sessions: HashMap<String, String>,
    active: HashMap<String, Active>,
    finished: HashMap<String, Vec<TurnOutcome>>,
    pending: Vec<NativeQuestionRequest>,
    seen_permissions: HashSet<String>,
    withdrawn: Vec<String>,
    models: HashMap<String, Value>,
    v1_questions: HashMap<String, Vec<String>>,
    /// Correlates location-scoped forms without assuming a session or a
    /// globally unique vendor form ID.
    server_forms: HashMap<(String, String), String>,
    server_form_seen: HashSet<(String, String)>,
    server_form_order: std::collections::VecDeque<(String, String)>,
}
fn parse_supported_opencode_version(raw: &str) -> Result<bool, AdapterError> {
    let version = raw
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_start_matches('v');
    let major = version
        .split('.')
        .next()
        .and_then(|n| n.parse::<u64>().ok());
    let components: Vec<u64> = version.split('.').filter_map(|v| v.parse().ok()).collect();
    if components.len() != 3
        || !(major == Some(2) || (major == Some(1) && (components[1], components[2]) >= (14, 19)))
    {
        return Err(
            AdapterError::new("OpenCode HTTP requires 1.14.19 or newer, or 2.x")
                .with_code("unsupportedOperation"),
        );
    }
    Ok(major == Some(1))
}

impl OpenCodeHttpAdapter {
    fn scoped_path(&self, path: &str, directory: &str) -> Result<String, AdapterError> {
        if !self.v1 {
            return Ok(path.to_owned());
        }
        let mut url = reqwest::Url::parse(&format!("http://localhost{path}"))
            .map_err(|_| AdapterError::new("invalid OpenCode API path"))?;
        url.query_pairs_mut().append_pair("directory", directory);
        Ok(format!("{}?{}", url.path(), url.query().unwrap_or("")))
    }
    pub fn connect(data_dir: &Path) -> Result<Self, AdapterError> {
        Self::connect_instance(data_dir, "default")
    }

    pub fn connect_instance(data_dir: &Path, instance: &str) -> Result<Self, AdapterError> {
        let executable =
            super::opencode_adapter::resolve_opencode_executable().map_err(AdapterError::new)?;
        let version = std::process::Command::new(&executable)
            .arg("--version")
            .output()
            .map_err(|_| AdapterError::new("cannot inspect OpenCode version"))?;
        let version = String::from_utf8_lossy(&version.stdout);
        let v1 = parse_supported_opencode_version(&version)?;
        let root = runtime_state_dir(data_dir, "opencode", instance)
            .map_err(|_| AdapterError::new("cannot create private OpenCode runtime"))?;
        let backend = ManagedBackend::new(WorkerSpec {
            instance: format!("opencode:{instance}"),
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
            env_from_file: Vec::new(),
            env_aliases: if v1 {
                vec![("OPENCODE_API_KEY".into(), "OPENCODE_GO_API_KEY".into())]
            } else {
                Vec::new()
            },
            protocol: HealthProtocol::JsonBasic {
                path: if v1 { "/global/health" } else { "/api/info" }.into(),
                password_env: if v1 {
                    "OPENCODE_SERVER_PASSWORD"
                } else {
                    "OPENCODE_PASSWORD"
                }
                .into(),
                username: "opencode".into(),
            },
        });
        Ok(Self {
            v1,
            backend,
            manager: HttpServerManager::new(&root),
            connection: None,
            sessions: HashMap::new(),
            active: HashMap::new(),
            finished: HashMap::new(),
            pending: Vec::new(),
            seen_permissions: HashSet::new(),
            withdrawn: Vec::new(),
            models: HashMap::new(),
            v1_questions: HashMap::new(),
            server_forms: HashMap::new(),
            server_form_seen: HashSet::new(),
            server_form_order: std::collections::VecDeque::new(),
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
        let event_path = if self.v1 {
            "/global/event"
        } else {
            "/api/event"
        };
        let address = format!("http://127.0.0.1:{}{event_path}", endpoint.identity.port);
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
        self.request_at(method, path, body, None)
    }

    fn request_at(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        directory: Option<&str>,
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
        if let Some(directory) = directory {
            let mut url = reqwest::Url::parse("http://localhost/").expect("constant URL");
            url.query_pairs_mut().append_pair("directory", directory);
            let encoded = url
                .query()
                .unwrap_or("")
                .strip_prefix("directory=")
                .unwrap_or("")
                .replace('+', "%20");
            request = request.header("x-opencode-directory", encoded);
        }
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
                        self.withdrawn
                            .extend(self.server_forms.drain().map(|(_, id)| id));
                        self.server_form_seen.clear();
                        self.server_form_order.clear();
                    }
                    break;
                }
                _ => break,
            };
            let event = if self.v1 {
                event.get("payload").cloned().unwrap_or(Value::Null)
            } else {
                event
            };
            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
            let data = event
                .get(if self.v1 { "properties" } else { "data" })
                .cloned()
                .unwrap_or(Value::Null);
            let location = event.pointer("/location/directory").and_then(Value::as_str);
            if !self.v1
                && matches!(kind, "form.replied" | "form.cancelled")
                && data.get("sessionID").and_then(Value::as_str) == Some("global")
                && let (Some(directory), Some(id)) =
                    (location, data.get("id").and_then(Value::as_str))
                && let Some(token) = self
                    .server_forms
                    .remove(&(directory.to_owned(), id.to_owned()))
            {
                self.withdrawn.push(token);
            }
            if !self.v1
                && kind == "form.created"
                && let Some(form) = data.get("form")
                && let (Some(sid), Some(id), Some(fields)) = (
                    form.get("sessionID").and_then(Value::as_str),
                    form.get("id").and_then(Value::as_str),
                    form.get("fields").and_then(Value::as_array),
                )
                && fields.iter().any(|field| {
                    field.get("type").and_then(Value::as_str) == Some("external")
                        && field
                            .get("url")
                            .and_then(Value::as_str)
                            .and_then(|url| reqwest::Url::parse(url).ok())
                            .is_none_or(|url| !matches!(url.scheme(), "http" | "https"))
                })
                && (self.active.contains_key(sid) || (sid == "global" && location.is_some()))
            {
                let cancelled = self
                    .request_at(
                        reqwest::Method::DELETE,
                        &format!("/api/session/{sid}/form/{id}"),
                        None,
                        if sid == "global" { location } else { None },
                    )
                    .is_ok();
                if cancelled && let Some(active) = self.active.get_mut(sid) {
                    active.status = TurnStatus::Failed;
                    active.error = Some("OpenCode external form URL must use HTTP or HTTPS".into());
                }
                if !cancelled && let Some(conn) = self.connection.as_mut() {
                    conn.stream_dead = true;
                }
                continue;
            }
            if self.v1
                && kind == "question.asked"
                && let (Some(sid), Some(id), Some(questions)) = (
                    data.get("sessionID").and_then(Value::as_str),
                    data.get("id").and_then(Value::as_str),
                    data.get("questions").and_then(Value::as_array),
                )
                && self.sessions.contains_key(sid)
                && self.seen_permissions.insert(format!("form:{id}"))
            {
                let mut properties = serde_json::Map::new();
                let mut keys = Vec::new();
                for (index, question) in questions.iter().enumerate() {
                    let key = format!("q{index:04}");
                    let multi = question.get("multiple").and_then(Value::as_bool) == Some(true);
                    let custom = question
                        .get("custom")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    let options: Vec<Value> = question
                        .get("options")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|o| {
                            o.get("label")
                                .and_then(Value::as_str)
                                .map(|label| json!({"const":label,"title":label,"description":o.get("description").and_then(Value::as_str).unwrap_or("")}))
                        })
                        .collect();
                    let mut prop = json!({"type":if multi { "array" } else { "string" },"title":question.get("question").and_then(Value::as_str).unwrap_or("Question"),"x-pharos-allow-custom":custom});
                    if multi {
                        prop["items"] = json!({"type":"string"});
                    }
                    if !options.is_empty() {
                        let target = if multi { &mut prop["items"] } else { &mut prop };
                        target[if custom { "x-pharos-options" } else { "anyOf" }] = json!(options);
                    }
                    properties.insert(key.clone(), prop);
                    keys.push(key);
                }
                if !keys.is_empty() {
                    self.v1_questions.insert(id.to_owned(), keys.clone());
                    self.pending.push(NativeQuestionRequest { native_id:json!(id),method:"elicitation/create".into(),session_id:sid.into(),payload:json!({"_pharosTransport":"opencode-http","sessionId":sid,"mode":"form","message":"OpenCode question","requestedSchema":{"type":"object","properties":properties,"required":keys}}) });
                }
            }
            if kind == "form.created"
                && let Some(form) = data.get("form")
                && let (Some(sid), Some(id), Some(fields)) = (
                    form.get("sessionID").and_then(Value::as_str),
                    form.get("id").and_then(Value::as_str),
                    form.get("fields").and_then(Value::as_array),
                )
                && (self.sessions.contains_key(sid) || (sid == "global" && location.is_some()))
                && (sid == "global" || self.seen_permissions.insert(format!("form:{id}")))
                && (sid != "global"
                    || !self
                        .server_form_seen
                        .contains(&(location.unwrap_or("").to_owned(), id.to_owned())))
            {
                let mut properties = serde_json::Map::new();
                let mut required = Vec::new();
                let mut external_urls = serde_json::Map::new();
                for (index, field) in fields.iter().enumerate() {
                    let (Some(key), Some(kind)) = (
                        field.get("key").and_then(Value::as_str),
                        field.get("type").and_then(Value::as_str),
                    ) else {
                        continue;
                    };
                    let multi = kind == "multiselect";
                    let external = kind == "external";
                    let kind = if multi {
                        "array"
                    } else if external {
                        "boolean"
                    } else {
                        kind
                    };
                    let mut property = json!({"type":kind,"title":field.get("description").or_else(||field.get("title")).and_then(Value::as_str).unwrap_or(key)});
                    property["x-pharos-order"] = json!(index);
                    if external {
                        property["x-pharos-external"] = json!(true);
                        property["const"] = json!(true);
                        if let Some(url) = field.get("url") {
                            external_urls.insert(key.to_owned(), url.clone());
                        }
                    }
                    if let Some(when) = field.get("when") {
                        property["x-pharos-when"] = when.clone();
                    }
                    if field.get("hidden").and_then(Value::as_bool) == Some(true) {
                        property["x-pharos-hidden"] = json!(true);
                    }
                    if multi {
                        property["items"] = json!({"type":"string"});
                    }
                    for constraint in [
                        "minimum",
                        "maximum",
                        "minLength",
                        "maxLength",
                        "pattern",
                        "format",
                        "default",
                        "minItems",
                        "maxItems",
                    ] {
                        if let Some(value) = field.get(constraint) {
                            property[constraint] = value.clone();
                        }
                    }
                    let custom = field.get("custom").and_then(Value::as_bool) == Some(true);
                    if custom {
                        property["x-pharos-allow-custom"] = json!(true);
                    }
                    if let Some(options) = field.get("options").and_then(Value::as_array) {
                        let values: Vec<Value> = options
                            .iter()
                            .filter_map(|option| option.get("value").and_then(Value::as_str).map(|value| json!({"const":value,"title":option.get("label").and_then(Value::as_str).unwrap_or(value),"description":option.get("description").and_then(Value::as_str).unwrap_or("")})))
                            .collect();
                        if !values.is_empty() {
                            let target = if multi {
                                &mut property["items"]
                            } else {
                                &mut property
                            };
                            target[if custom { "x-pharos-options" } else { "anyOf" }] =
                                json!(values);
                        }
                    }
                    if external
                        || field
                            .get("required")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                    {
                        required.push(key.to_owned());
                    }
                    properties.insert(key.to_owned(), property);
                }
                if !properties.is_empty() {
                    let (native_id, public_id, scope) = if sid == "global" {
                        let directory = location.expect("global forms require a location");
                        let instance = self
                            .connection
                            .as_ref()
                            .expect("event connection")
                            .endpoint
                            .identity
                            .instance
                            .clone();
                        let token = format!("server-form-{}", uuid::Uuid::new_v4());
                        let key = (directory.to_owned(), id.to_owned());
                        self.server_forms.insert(key.clone(), token.clone());
                        self.server_form_seen.insert(key.clone());
                        self.server_form_order.push_back(key);
                        // Retain recent completed IDs as tombstones so late
                        // event redelivery cannot resurrect a resolved card.
                        while self.server_form_order.len() > 4096 {
                            if let Some(old) = self.server_form_order.pop_front() {
                                if self.server_forms.contains_key(&old) {
                                    self.server_form_order.push_back(old);
                                    break;
                                }
                                self.server_form_seen.remove(&old);
                            }
                        }
                        (
                            token,
                            format!("@server:{instance}"),
                            json!({"kind":"server","providerInstance":instance,"directory":directory}),
                        )
                    } else {
                        (id.to_owned(), sid.to_owned(), Value::Null)
                    };
                    self.pending.push(NativeQuestionRequest {
                        native_id: json!(native_id), method: "elicitation/create".into(), session_id: public_id,
                        payload: json!({"_pharosTransport":"opencode-http","_pharosExternalUrls":external_urls,"_pharosServerScope":scope,"_pharosFormId":id,"sessionId":sid,"mode":"form","message":form.get("title"),"requestedSchema":{"type":"object","properties":properties,"required":required}}),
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
                let payload = json!({"_pharosTransport":"opencode-http","sessionId":sid,"toolCall":{"title":data.get(if self.v1 { "permission" } else { "action" }),"rawInput":data.get(if self.v1 { "patterns" } else { "resources" })},"options":[{"optionId":"once","kind":"allow_once"},{"optionId":"always","kind":"allow_always"},{"optionId":"reject","kind":"reject_once"}]});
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
            if self.v1 {
                if kind == "session.status"
                    && data.pointer("/status/type").and_then(Value::as_str) == Some("busy")
                {
                    active.delivered = true;
                }
                if kind == "message.updated"
                    && data.pointer("/info/role").and_then(Value::as_str) == Some("assistant")
                    && let Some(id) = data.pointer("/info/id").and_then(Value::as_str)
                {
                    active.assistant_ids.insert(id.to_owned());
                }
                // v1 prompt_async returns 204 and this adapter does not supply a
                // user message ID. Session + assistant role alone cannot bind a
                // part to our prompt under concurrent writers. Keep the legacy
                // text path, but do not assign structured parts to this turn.
                if active.delivered
                    && kind == "message.part.updated"
                    && data.pointer("/part/type").and_then(Value::as_str) == Some("text")
                    && let (Some(mid), Some(id), Some(text)) = (
                        data.pointer("/part/messageID").and_then(Value::as_str),
                        data.pointer("/part/id").and_then(Value::as_str),
                        data.pointer("/part/text").and_then(Value::as_str),
                    )
                    && active.assistant_ids.contains(mid)
                {
                    active.parts.insert(id.to_owned(), text.to_owned());
                    active.text = active.parts.values().cloned().collect();
                }
                if active.delivered && kind == "session.idle" && !active.status.is_terminal() {
                    if active.cancel_requested {
                        active.idle_after_cancel = true;
                    } else {
                        active.status = TurnStatus::Completed;
                    }
                }
                if kind == "session.error" {
                    active.status = TurnStatus::Failed;
                }
                continue;
            }
            if kind == "session.inbox.delivered"
                && data.get("inboxID").and_then(Value::as_str) == Some(&active.inbox_id)
            {
                active.delivered = true;
            }
            if !active.delivered {
                continue;
            }
            if active.status.is_terminal() {
                continue;
            }
            if kind == "session.step.started" {
                if let Some(id) = data["assistantMessageID"].as_str() { active.assistant_ids.insert(id.into()); }
            }
            if data["assistantMessageID"].as_str().is_some_and(|id| active.assistant_ids.contains(id)) {
                active.projection.event(kind, &data);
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
        let mut body = if self.v1 {
            json!({})
        } else {
            json!({"location":{"directory":request.workspace_path}})
        };
        let mut selected_model = None;
        if let Some(model) = request.model {
            let (provider, id) = model
                .split_once('/')
                .filter(|(provider, id)| !provider.is_empty() && !id.is_empty())
                .ok_or_else(|| AdapterError::new("OpenCode model must be provider/model"))?;
            selected_model = Some(if self.v1 {
                json!({"providerID":provider,"modelID":id})
            } else {
                json!({"providerID":provider,"id":id})
            });
            if !self.v1 {
                body["model"] = selected_model.clone().unwrap();
            }
        }
        let path = self.scoped_path(
            if self.v1 { "/session" } else { "/api/session" },
            &request.workspace_path,
        )?;
        let response = self.request(reqwest::Method::POST, &path, Some(body))?;
        let data = response.get("data").unwrap_or(&response);
        let id = data
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::new("OpenCode session create omitted id"))?
            .to_owned();
        let cwd = data
            .pointer(if self.v1 {
                "/directory"
            } else {
                "/location/directory"
            })
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::new("OpenCode session create omitted directory"))?
            .to_owned();
        if std::fs::canonicalize(&cwd)
            .map_err(|_| AdapterError::new("OpenCode workspace is unavailable"))?
            != std::fs::canonicalize(&request.workspace_path)
                .map_err(|_| AdapterError::new("requested workspace is unavailable"))?
        {
            return Err(AdapterError::new(
                "OpenCode created a session in the wrong workspace",
            ));
        }
        self.sessions.insert(id.clone(), cwd);
        if let Some(model) = selected_model {
            self.models.insert(id.clone(), model);
        }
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
        let path = self.scoped_path(
            &format!(
                "{}/{vendor_session_id}",
                if self.v1 { "/session" } else { "/api/session" }
            ),
            &request.workspace_path,
        )?;
        let response = self.request(reqwest::Method::GET, &path, None)?;
        let data = response.get("data").unwrap_or(&response);
        let cwd = data
            .pointer(if self.v1 {
                "/directory"
            } else {
                "/location/directory"
            })
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::new("OpenCode resume omitted workspace"))?;
        if std::fs::canonicalize(cwd)
            .map_err(|_| AdapterError::new("OpenCode workspace is unavailable"))?
            != std::fs::canonicalize(&request.workspace_path)
                .map_err(|_| AdapterError::new("requested workspace is unavailable"))?
        {
            return Err(AdapterError::new(
                "OpenCode session workspace differs from Pharos; verify the original directory before resuming",
            ));
        }
        self.sessions
            .insert(vendor_session_id.to_owned(), cwd.to_owned());
        if let Some(model) = request.model
            && let Some((provider, id)) = model.split_once('/')
        {
            self.models.insert(
                vendor_session_id.into(),
                if self.v1 {
                    json!({"providerID":provider,"modelID":id})
                } else {
                    json!({"providerID":provider,"id":id})
                },
            );
        }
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
        let directory = self.sessions.get(session_id).expect("known session");
        let path = self.scoped_path(
            &format!(
                "{}/{session_id}/{}",
                if self.v1 { "/session" } else { "/api/session" },
                if self.v1 { "prompt_async" } else { "prompt" }
            ),
            directory,
        )?;
        let mut body = if self.v1 {
            json!({"parts":[{"type":"text","text":prompt}]})
        } else {
            json!({"text":prompt})
        };
        if self.v1
            && let Some(model) = self.models.get(session_id)
        {
            body["model"] = model.clone();
        }
        let response = self.request(reqwest::Method::POST, &path, Some(body))?;
        let data = response.get("data").unwrap_or(&response);
        let inbox = if self.v1 {
            "v1-async"
        } else {
            data.get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| AdapterError::new("OpenCode prompt response omitted input id"))?
        };
        let turn_id = format!("opencode-http-turn-{}", uuid::Uuid::new_v4());
        self.active.insert(
            session_id.into(),
            Active {
                turn_id: turn_id.clone(),
                inbox_id: inbox.into(),
                delivered: false,
                cancel_requested: false,
                idle_after_cancel: false,
                text: String::new(),
                status: TurnStatus::InProgress,
                assistant_ids: HashSet::new(),
                parts: std::collections::BTreeMap::new(),
                projection: Projection::default(),
                error: None,
            },
        );
        Ok(StartedTurn {
            session_id: session_id.into(),
            turn_id,
        })
    }
    fn active_turn_id(&self, session_id: &str) -> Option<String> {
        self.active.get(session_id).map(|turn| turn.turn_id.clone())
    }

    fn supports_correlated_interrupt(&self, _session_id: &str) -> bool {
        // Both HTTP versions cancel by Session, without an expected-turn fence.
        false
    }

    fn interrupt(&mut self, session_id: &str) -> Result<InterruptOutcome, AdapterError> {
        self.drain_events();
        if self.active.get(session_id).is_none_or(|active| active.status.is_terminal()) {
            return Ok(InterruptOutcome { session_id: session_id.into(), turn_id: None, turn_status: None });
        }
        let directory = self
            .sessions
            .get(session_id)
            .ok_or_else(|| AdapterError::new("unknown OpenCode session"))?;
        let path = self.scoped_path(
            &format!(
                "{}/{session_id}/{}",
                if self.v1 { "/session" } else { "/api/session" },
                if self.v1 { "abort" } else { "interrupt" }
            ),
            directory,
        )?;
        self.request(reqwest::Method::POST, &path, Some(json!({})))?;
        if self.v1
            && let Some(active) = self.active.get_mut(session_id)
        {
            // v1 only acknowledges abort; idle alone cannot establish whether
            // cancellation or natural completion won the race.
            active.cancel_requested = true;
        }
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
            if active.idle_after_cancel {
                self.active.remove(session_id);
                return Err(AdapterError::new("OpenCode became idle after abort; turn outcome unknown"));
            }
            if active.status.is_terminal() {
                let active = self.active.remove(session_id).expect("active turn");
                let outcome = TurnOutcome {
                    turn_id: active.turn_id,
                    status: active.status,
                    raw_status: format!("{:?}", active.status),
                    assistant_text: active.text,
                    vendor_error: active.error,
                    parts: active.projection.parts,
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
            vendor_error: active.error.clone(),
            parts: active.projection.parts.clone(),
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
        let correlation_id = request
            .native_id
            .as_str()
            .ok_or_else(|| AdapterError::new("invalid OpenCode permission id"))?;
        let server_scope = request
            .payload
            .get("_pharosServerScope")
            .filter(|v| !v.is_null());
        let directory = server_scope
            .and_then(|scope| scope.get("directory"))
            .and_then(Value::as_str);
        let id = if server_scope.is_some() {
            request
                .payload
                .get("_pharosFormId")
                .and_then(Value::as_str)
                .ok_or_else(|| AdapterError::new("missing OpenCode server form id"))?
        } else {
            correlation_id
        };
        if server_scope.is_some() && directory.is_none() {
            return Err(AdapterError::new("missing OpenCode server form location"));
        }
        if request.method == "elicitation/create" {
            let result = reply.get("result").unwrap_or(&reply);
            if self.v1 {
                let directory = self
                    .sessions
                    .get(&request.session_id)
                    .ok_or_else(|| AdapterError::new("unknown OpenCode session"))?;
                let accept = result.get("action").and_then(Value::as_str) == Some("accept");
                let path = self.scoped_path(
                    &format!("/question/{id}/{}", if accept { "reply" } else { "reject" }),
                    directory,
                )?;
                let body = if accept {
                    let content = result
                        .get("content")
                        .and_then(Value::as_object)
                        .ok_or_else(|| AdapterError::new("missing OpenCode answers"))?;
                    let keys = self.v1_questions.get(id).ok_or_else(|| {
                        AdapterError::new("OpenCode question is no longer active")
                    })?;
                    let answers: Vec<Value> = keys
                        .iter()
                        .map(|key| match content.get(key) {
                            Some(Value::Array(items)) => json!(items),
                            Some(Value::String(value)) => json!([value]),
                            _ => json!([]),
                        })
                        .collect();
                    json!({"answers":answers})
                } else {
                    json!({})
                };
                self.request(reqwest::Method::POST, &path, Some(body))?;
                self.v1_questions.remove(id);
                self.seen_permissions.remove(&format!("form:{id}"));
                return Ok(());
            }
            if result.get("action").and_then(Value::as_str) != Some("accept") {
                self.request_at(
                    reqwest::Method::DELETE,
                    &format!(
                        "/api/session/{}/form/{id}",
                        if server_scope.is_some() {
                            "global"
                        } else {
                            &request.session_id
                        }
                    ),
                    None,
                    directory,
                )?;
                if let Some(directory) = directory {
                    self.server_forms
                        .remove(&(directory.to_owned(), id.to_owned()));
                }
                self.seen_permissions.remove(&format!("form:{id}"));
                return Ok(());
            }
            let answer = result
                .get("content")
                .cloned()
                .ok_or_else(|| AdapterError::new("missing OpenCode form answer"))?;
            self.request_at(
                reqwest::Method::POST,
                &format!(
                    "/api/session/{}/form/{id}/reply",
                    if server_scope.is_some() {
                        "global"
                    } else {
                        &request.session_id
                    }
                ),
                Some(json!({"answer":answer})),
                directory,
            )?;
            if let Some(directory) = directory {
                self.server_forms
                    .remove(&(directory.to_owned(), id.to_owned()));
            }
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
        let directory = self
            .sessions
            .get(&request.session_id)
            .ok_or_else(|| AdapterError::new("unknown OpenCode session"))?;
        let path = if self.v1 {
            self.scoped_path(&format!("/permission/{id}/reply"), directory)?
        } else {
            format!("/api/session/{}/permission/{id}/reply", request.session_id)
        };
        self.request(
            reqwest::Method::POST,
            &path,
            Some(if self.v1 {
                json!({"reply":decision})
            } else {
                json!({"decision":decision})
            }),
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
        for directory in ["/work/one", "/work/two"] {
            sender.send(json!({"type":"form.created","location":{"directory":directory},"data":{"form":{"sessionID":"global","id":"same-vendor-id","fields":[{"key":"count","type":"integer"}]}}})).unwrap();
        }
        // Redelivery of the same provider event must not create a second card.
        sender.send(json!({"type":"form.created","location":{"directory":"/work/one"},"data":{"form":{"sessionID":"global","id":"same-vendor-id","fields":[{"key":"count","type":"integer"}]}}})).unwrap();
        sender.send(json!({"type":"form.replied","location":{"directory":"/work/one"},"data":{"sessionID":"global","id":"same-vendor-id"}})).unwrap();
        // An old create frame arriving after settlement must not resurrect it.
        sender.send(json!({"type":"form.created","location":{"directory":"/work/one"},"data":{"form":{"sessionID":"global","id":"same-vendor-id","fields":[{"key":"count","type":"integer"}]}}})).unwrap();
        drop(sender);
        let mut adapter = OpenCodeHttpAdapter {
            v1: false,
            backend: ManagedBackend::new(WorkerSpec {
                instance: "test".into(),
                state_dir: root.clone(),
                executable: root.clone(),
                arguments: vec![],
                working_dir: root.clone(),
                isolated_home: None,
                env_aliases: vec![],
                env_from_file: Vec::new(),
                protocol: HealthProtocol::JsonBasic {
                    path: "/api/info".into(),
                    password_env: "OPENCODE_PASSWORD".into(),
                    username: "opencode".into(),
                },
            }),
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
                        control_socket: root.clone(),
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
            models: HashMap::new(),
            v1_questions: HashMap::new(),
            server_forms: HashMap::new(),
            server_form_seen: HashSet::new(),
            server_form_order: std::collections::VecDeque::new(),
        };
        let pending = adapter.take_native_questions();
        assert_eq!(pending.len(), 4);
        assert!(pending.iter().any(|q| {
            q.method == "elicitation/create"
                && q.payload
                    .pointer("/requestedSchema/properties/q0/anyOf")
                    .is_some()
        }));
        let globals: Vec<_> = pending
            .iter()
            .filter(|q| q.payload["_pharosServerScope"]["kind"] == "server")
            .collect();
        assert_eq!(globals.len(), 2);
        assert_ne!(globals[0].native_id, globals[1].native_id);
        assert_ne!(
            globals[0].payload["_pharosServerScope"]["directory"],
            globals[1].payload["_pharosServerScope"]["directory"]
        );
        let mut withdrawn = adapter.take_withdrawn_native();
        withdrawn.sort();
        assert_eq!(withdrawn.len(), 4);
        assert!(withdrawn.contains(&"f".to_owned()));
        assert!(withdrawn.contains(&"p".to_owned()));
        for q in globals {
            assert!(withdrawn.contains(&q.native_id.as_str().unwrap().to_owned()));
        }
        assert!(adapter.take_withdrawn_native().is_empty());
    }

    fn unit_adapter(v1: bool, events: Receiver<Value>) -> OpenCodeHttpAdapter {
        let root = PathBuf::from("/tmp/pharos-opencode-adapter-unit-only");
        OpenCodeHttpAdapter {
            v1,
            backend: ManagedBackend::new(WorkerSpec {
                instance: "test".into(),
                state_dir: root.clone(),
                executable: root.clone(),
                arguments: vec![],
                working_dir: root.clone(),
                isolated_home: None,
                env_aliases: vec![],
                env_from_file: Vec::new(),
                protocol: HealthProtocol::JsonBasic {
                    path: if v1 { "/global/health" } else { "/api/info" }.into(),
                    password_env: if v1 {
                        "OPENCODE_SERVER_PASSWORD"
                    } else {
                        "OPENCODE_PASSWORD"
                    }
                    .into(),
                    username: "opencode".into(),
                },
            }),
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
                        control_socket: root.clone(),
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
            models: HashMap::new(),
            v1_questions: HashMap::new(),
            server_forms: HashMap::new(),
            server_form_seen: HashSet::new(),
            server_form_order: std::collections::VecDeque::new(),
        }
    }

    #[test]
    fn version_gate_distinguishes_v1_v2_and_rejects_unsupported_upgrades() {
        assert!(parse_supported_opencode_version("opencode 1.14.19").unwrap());
        assert!(parse_supported_opencode_version("1.15.0").unwrap());
        assert!(!parse_supported_opencode_version("opencode v2.2.4").unwrap());
        assert!(!parse_supported_opencode_version("opencode v2.2.6").unwrap());
        for unsupported in [
            "opencode 1.14.18",
            "0.9.0",
            "opencode v3.0.0",
            "opencode 2.2",
            "opencode dev",
            "",
        ] {
            match parse_supported_opencode_version(unsupported) {
                Err(err) => assert_eq!(err.code, Some("unsupportedOperation")),
                Ok(v1) => panic!("{unsupported:?} must be rejected, got v1={v1}"),
            }
        }
    }

    #[test]
    fn v1_unbound_assistant_parts_are_not_attributed_to_the_current_turn() {
        let (sender, events) = mpsc::channel();
        let mut adapter = unit_adapter(true, events);
        adapter.active.insert("s".into(), Active { turn_id:"t".into(), inbox_id:"v1-async".into(), delivered:true,
            cancel_requested:false, idle_after_cancel:false, text:String::new(), status:TurnStatus::InProgress,
            assistant_ids:HashSet::new(), parts:Default::default(), projection:Projection::default(), error:None });
        for (kind, data) in [
            ("message.updated", json!({"sessionID":"s","info":{"role":"assistant","id":"foreign","parentID":"other-prompt"}})),
            ("message.part.updated", json!({"sessionID":"s","part":{"messageID":"foreign","id":"p","type":"tool","callID":"x","tool":"read","state":{"status":"completed","output":"other"}}})),
        ] { sender.send(json!({"payload":{"type":kind,"properties":data}})).unwrap(); }
        assert!(adapter.peek_turn("s").unwrap().parts.is_empty());
    }

    #[test]
    fn v2_execution_events_project_only_current_session_and_step() {
        let (sender, events) = mpsc::channel();
        let mut adapter = unit_adapter(false, events);
        adapter.active.insert("s".into(), Active { turn_id:"t".into(), inbox_id:"in".into(), delivered:false,
            cancel_requested:false, idle_after_cancel:false, text:String::new(), status:TurnStatus::InProgress,
            assistant_ids:HashSet::new(), parts:Default::default(), projection:Projection::default(), error:None });
        for (kind, data) in [
            ("session.inbox.delivered", json!({"sessionID":"s","inboxID":"in"})),
            ("session.step.started", json!({"sessionID":"s","assistantMessageID":"m"})),
            ("session.tool.input.started", json!({"sessionID":"other","assistantMessageID":"m","id":"x","name":"bad"})),
            ("session.reasoning.ended", json!({"sessionID":"s","assistantMessageID":"m","ordinal":0,"text":"think"})),
            ("session.tool.input.started", json!({"sessionID":"s","assistantMessageID":"m","id":"x","name":"read"})),
            ("session.tool.called", json!({"sessionID":"s","assistantMessageID":"m","id":"x","input":{"path":"a"},"executed":true})),
            ("session.tool.failed", json!({"sessionID":"s","assistantMessageID":"m","id":"x","error":{"message":"failed"}})),
            ("session.text.ended", json!({"sessionID":"s","assistantMessageID":"m","ordinal":1,"text":"answer"})),
            ("session.step.ended", json!({"sessionID":"s","assistantMessageID":"m","tokens":{"input":4,"output":2}})),
        ] { sender.send(json!({"type":kind,"data":data})).unwrap(); }
        let peek = adapter.peek_turn("s").unwrap();
        assert_eq!(peek.parts.len(), 4);
        assert!(matches!(&peek.parts[0], TurnPart::Reasoning { text, .. } if text == "think"));
        assert!(matches!(&peek.parts[1], TurnPart::ToolCall { status:ToolCallStatus::Failed, .. }));
        sender.send(json!({"type":"session.execution.succeeded","data":{"sessionID":"s"}})).unwrap();
        let result=adapter.wait_turn("s","t",Duration::from_secs(1)).unwrap();
        assert_eq!(result.parts, peek.parts);
    }

    #[test]
    fn steer_is_explicitly_rejected_pre_send() {
        let (_sender, events) = mpsc::channel();
        let mut adapter = unit_adapter(false, events);
        let err = adapter
            .send_prompt("s", "interrupt with steer", PromptMode::Steer)
            .expect_err("OpenCode HTTP steer must be explicitly rejected");
        assert_eq!(err.code, Some("unsupportedOperation"));
        assert!(err.pre_send);
    }

    #[test]
    fn stream_disconnect_during_active_turn_fails_as_unknown_never_completed() {
        let (sender, events) = mpsc::channel();
        drop(sender);
        let mut adapter = unit_adapter(false, events);
        adapter.active.insert(
            "s".into(),
            Active {
                turn_id: "t1".into(),
                inbox_id: "in1".into(),
                delivered: true,
                cancel_requested: false,
                idle_after_cancel: false,
                text: "partial".into(),
                status: TurnStatus::InProgress,
                assistant_ids: HashSet::new(),
                parts: std::collections::BTreeMap::new(),
                projection: Projection::default(),
                error: None,
            },
        );
        assert!(!adapter.supports_correlated_interrupt("s"));
        assert_eq!(adapter.active_turn_id("s").as_deref(), Some("t1"));
        assert_eq!(adapter.active_turn_id("other"), None);
        let err = adapter
            .wait_turn("s", "t1", Duration::from_millis(200))
            .expect_err("dropped event stream must not fabricate completion");
        assert!(err.message.contains("unknown"), "{err}");
    }

    #[test]
    fn session_only_abort_never_advertises_exact_turn_interrupt() {
        for v1 in [true, false] {
            let (_sender, events) = std::sync::mpsc::channel();
            let adapter = unit_adapter(v1, events);
            assert!(!adapter.supports_correlated_interrupt("s"));
            assert!(!adapter.manifest().capabilities.iter().any(|cap| cap == "turn.interrupt"));
        }
    }

    #[test]
    fn v1_idle_after_abort_does_not_invent_cancelled_or_completed() {
        let (sender, events) = mpsc::channel();
        let mut adapter = unit_adapter(true, events);
        adapter.active.insert("s".into(), Active {
            turn_id: "t".into(), inbox_id: "v1-async".into(), delivered: true,
            cancel_requested: true, idle_after_cancel: false, text: String::new(),
            status: TurnStatus::InProgress, assistant_ids: HashSet::new(),
            parts: std::collections::BTreeMap::new(), projection: Projection::default(), error: None,
        });
        sender.send(json!({"payload":{"type":"session.idle","properties":{"sessionID":"s"}}})).unwrap();
        let error = adapter.wait_turn("s", "t", Duration::from_millis(100)).unwrap_err();
        assert!(error.message.contains("outcome unknown"), "{error}");
    }

    #[test]
    fn v1_and_v2_scoped_paths_match_protocol_versions() {
        let (_s1, e1) = mpsc::channel();
        let v1 = unit_adapter(true, e1);
        assert_eq!(
            v1.scoped_path("/session", "/tmp/work dir").unwrap(),
            "/session?directory=%2Ftmp%2Fwork+dir"
        );
        let (_s2, e2) = mpsc::channel();
        let v2 = unit_adapter(false, e2);
        assert_eq!(
            v2.scoped_path("/api/session", "/tmp/work dir").unwrap(),
            "/api/session"
        );
    }
}
