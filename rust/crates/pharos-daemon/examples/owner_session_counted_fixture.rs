//! Synthetic counted adapter behind real owner HTTP, lifecycle receipts and streams.
//! NodeRuntime/HITL workers are intentionally not started by this example.
use std::{path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicUsize, Ordering}}, time::Duration, os::unix::fs::PermissionsExt};
use pharos_agent_session::{AdapterError, InterruptOutcome, PromptMode, SessionAdapter, StartSessionRequest, StartedSession, StartedTurn, TurnOutcome, TurnStatus};
use pharos_api::{AdapterKind, AdapterManifest, SendSessionMessageRequest};
use pharos_http::services::{CreateSessionRequest, RealSessionService, SessionAdapterChoice, SessionService};
use serde_json::{json, Value};

type Error = Box<dyn std::error::Error + Send + Sync>;
struct CountedAdapter { calls: Arc<AtomicUsize> }
impl SessionAdapter for CountedAdapter {
    fn kind(&self) -> AdapterKind { AdapterKind::Codex }
    fn manifest(&self) -> AdapterManifest { AdapterManifest { id: "synthetic-counted".into(), kind: AdapterKind::Codex, capabilities: vec!["session.list".into()] } }
    fn start_session(&mut self, _: StartSessionRequest) -> Result<StartedSession, AdapterError> { Ok(StartedSession { session_id: "synthetic-session".into(), vendor_thread_id: "synthetic-native".into() }) }
    fn send_prompt(&mut self, sid: &str, _: &str, _: PromptMode) -> Result<StartedTurn, AdapterError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(StartedTurn { session_id: sid.into(), turn_id: format!("synthetic-turn-{n}") })
    }
    fn interrupt(&mut self, _: &str) -> Result<InterruptOutcome, AdapterError> { Err(AdapterError::new("synthetic interrupt unsupported")) }
    fn wait_turn(&mut self, _: &str, turn_id: &str, _: Duration) -> Result<TurnOutcome, AdapterError> {
        Ok(TurnOutcome { turn_id: turn_id.into(), status: TurnStatus::Completed, raw_status: "completed".into(), assistant_text: "SYNTHETIC_ADAPTER_RESPONSE".into(), vendor_error: None, parts: vec![] })
    }
    fn read_turns(&mut self, _: &str) -> Result<Vec<TurnOutcome>, AdapterError> { Ok(vec![]) }
    fn close(&mut self) {}
}
fn private_file(path: &Path) -> Result<String, Error> {
    let m = std::fs::symlink_metadata(path)?;
    if !m.is_file() || m.file_type().is_symlink() || m.permissions().mode() & 0o777 != 0o600 { return Err("private regular file required".into()); }
    Ok(std::fs::read_to_string(path)?)
}
fn save(path: &Path, value: &Value) -> Result<(), Error> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    f.write_all(serde_json::to_string_pretty(value)?.as_bytes())?; f.sync_all()?; Ok(())
}
// Example-only response projection: actual Session service and receipts stay real.
#[derive(Clone)]
struct HistoryView { session: String, mode: Arc<std::sync::atomic::AtomicU8> }
fn project_history(value: &mut Value, mode: u8, session: &str) -> Result<(), Error> {
    if mode == 0 { return Ok(()); }
    let rows = value.as_array_mut().ok_or("history is not an array")?;
    if rows.len() != 2 || rows.iter().any(|row| row["sessionId"] != session) { return Err("fixture history scope mismatch".into()); }
    match mode {
        1 => { rows.pop(); }
        2 => {
            let output = rows[1]["assistantText"].as_array_mut().ok_or("missing synthetic output")?;
            if output.len() != 1 || output[0] != "SYNTHETIC_ADAPTER_RESPONSE" { return Err("unexpected synthetic output".into()); }
            output[0] = json!("SYNTHETIC_ADAPTER_RESPONSE_ENRICHED");
        }
        _ => return Err("invalid fixture mode".into()),
    }
    Ok(())
}
async fn history_projection(
    axum::extract::State(view): axum::extract::State<HistoryView>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::{body::{to_bytes, Body}, http::{header, Method, StatusCode}, response::IntoResponse};
    let target = request.method() == Method::GET && request.uri().path() == format!("/api/v1/sessions/{}/history", view.session);
    let response = next.run(request).await;
    let mode = view.mode.load(Ordering::SeqCst);
    if !target || mode == 0 || response.status() != StatusCode::OK { return response; }
    let (mut parts, body) = response.into_parts();
    let result = async {
        let bytes = to_bytes(body, 1_048_576).await.map_err(|_| ())?;
        let mut value: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
        project_history(&mut value, mode, &view.session).map_err(|_| ())?;
        serde_json::to_vec(&value).map_err(|_| ())
    }.await;
    match result {
        Ok(body) => { parts.headers.remove(header::CONTENT_LENGTH); axum::response::Response::from_parts(parts, Body::from(body)) }
        Err(()) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let root = PathBuf::from(std::env::args_os().nth(1).ok_or("root required")?);
    if std::env::args_os().count() != 2 || !root.is_absolute() { return Err("one absolute root required".into()); }
    let m = std::fs::symlink_metadata(&root)?;
    if m.file_type().is_symlink() || !m.is_dir() || m.permissions().mode() & 0o777 != 0o700 { return Err("private root required".into()); }
    let config: Value = serde_json::from_str(&private_file(&root.join("config.json"))?)?;
    let origin = config["browserOrigin"].as_str().ok_or("origin required")?;
    let expected_prompt = config["expectedPrompt"].as_str().filter(|s| !s.is_empty() && *s != "SYNTHETIC_SEED_HISTORY").ok_or("synthetic prompt required")?;
    let token = private_file(&root.join("owner-token"))?;
    let owner = pharos_daemon::AuthToken::new(token.trim())?;
    let node_dir = root.join("node"); let discovery = root.join("empty-discovery"); let workspace = root.join("workspace");
    std::fs::create_dir(&node_dir)?; std::fs::create_dir(&discovery)?; std::fs::create_dir(&workspace)?;
    let identity = pharos_mesh::MeshNodeIdentity { device_id: "fixture-owner".into(), display_name: "Synthetic fixture".into(), trust_group_id: "fixture".into(), membership_epoch: 1, signing_public_key_b64: String::new(), roles: vec!["session-host".into()] };
    let mut node = pharos_http::build_node_state(pharos_http::NodeOptions { data_dir: node_dir.clone(), identity, session_adapter: SessionAdapterChoice::None })?;
    node.hosts.set_discovery_root(discovery);
    let calls = Arc::new(AtomicUsize::new(0));
    let goals = pharos_goals::GoalsStore::open_node_path(&root.join("adapter-goals.sqlite3"))?;
    let service = Arc::new(RealSessionService::with_live_adapter_on_host("fixture-owner", Box::new(CountedAdapter { calls: calls.clone() }), goals, node.events.clone(), "codex").with_lifecycle_store(node.hosts.lifecycle().clone()).attach_surface_hub(node.surfaces.clone()));
    node.sessions = service.clone();
    // Do not start NodeRuntime: native_sessions is a different private instance.
    let session = service.create_session(CreateSessionRequest { workspace_path: workspace.to_str().ok_or("workspace is not UTF-8")?.to_owned(), ..Default::default() }).await.map_err(|_| "synthetic session create failed")?;
    service.send_message(&session.session_id, SendSessionMessageRequest { text: "SYNTHETIC_SEED_HISTORY".into(), request_id: Some("fixture-seed".into()) }).await.map_err(|_| "seed failed")?;
    if calls.load(Ordering::SeqCst) != 1 { return Err("seed count mismatch".into()); }
    // create_session already opened the live projection; mutate through the hub,
    // not its backing store, so HTTP and the retained stream see the same data.
    node.surfaces.apply_event(serde_json::from_value(json!({"sessionId":session.session_id,"kind":{"section":"terminal","payload":{"sessions":[{"id":"fixture-terminal","title":"Fixture terminal","state":"exited"}],"recentCommands":[],"truncated":false}}}))?)?;
    node.surfaces.append_terminal(&session.session_id, "fixture-terminal", b"SYNTHETIC_TERMINAL_OUTPUT\n")?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    if address.port() == 18790 { return Err("reserved port".into()); }
    let view = HistoryView { session: session.session_id.clone(), mode: Arc::new(std::sync::atomic::AtomicU8::new(0)) };
    let app = pharos_daemon::auth::with_node_browser_streams(pharos_http::node_router(node.clone()), owner, node.clone(), origin)?
        .layer(axum::middleware::from_fn_with_state(view.clone(), history_projection));
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let mut server = tokio::spawn(async move { axum::serve(listener, app).with_graceful_shutdown(async { let _ = stop_rx.await; }).await });
    let outcome = async {
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build()?;
        let base = format!("http://{address}");
        let denied = client.get(format!("{base}/api/v1/hosts")).send().await?;
        if denied.status() != reqwest::StatusCode::UNAUTHORIZED { return Err::<(), Error>("missing bearer accepted".into()); }
        let wrong = client.get(format!("{base}/api/v1/hosts")).bearer_auth("wrong-synthetic-token").header("Origin",origin).send().await?;
        if wrong.status() != reqwest::StatusCode::UNAUTHORIZED { return Err("incorrect bearer accepted".into()); }
        let ticket = client.post(format!("{base}/api/v1/sessions/{}/stream-tickets", session.session_id)).bearer_auth(token.trim()).header("Origin", "http://127.0.0.1:1").json(&json!({"kind":"session-events"})).send().await?;
        if ticket.status() != reqwest::StatusCode::FORBIDDEN { return Err("wrong stream-ticket origin accepted".into()); }
        let hosts = client.get(format!("{base}/api/v1/hosts")).bearer_auth(token.trim()).header("Origin",origin).send().await?;
        if hosts.status() != reqwest::StatusCode::OK { return Err("owner host read failed".into()); }
        let host_json: Value = hosts.json().await?;
        if !host_json["hosts"].as_array().is_some_and(|v| v.iter().any(|x| x["hostId"] == "fixture-owner" && x["isThisHost"] == true)) { return Err("owner identity mismatch".into()); }
        let surface = client.get(format!("{base}/api/v1/sessions/{}/surface", session.session_id)).bearer_auth(token.trim()).header("Origin",origin).send().await?;
        if surface.status() != reqwest::StatusCode::OK { return Err("surface read failed".into()); }
        let surface_json: Value = surface.json().await?;
        if !surface_json["capabilities"].as_array().is_some_and(|v| v.iter().any(|x| x["section"] == "terminal" && x["capability"] == "supported")) { return Err("terminal capability missing".into()); }
        if surface_json["sessionId"] != session.session_id || !surface_json["sections"]["terminal"]["sessions"].as_array().is_some_and(|v| v.len() == 1 && v[0]["id"] == "fixture-terminal" && v[0]["state"] == "exited") { return Err("terminal snapshot mismatch".into()); }
        // Exercise the real owner ticket and retained WebSocket, not just disk.
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
        let ticket_response = client.post(format!("{base}/api/v1/sessions/{}/stream-tickets", session.session_id)).bearer_auth(token.trim()).header("Origin",origin).json(&json!({"kind":"terminal","streamId":"fixture-terminal"})).send().await?;
        if ticket_response.status() != reqwest::StatusCode::OK { return Err("terminal ticket failed".into()); }
        let ticket: Value = ticket_response.json().await?;
        let mut ws_request = format!("ws://{address}/api/v1/sessions/{}/terminal/fixture-terminal", session.session_id).into_client_request()?;
        ws_request.headers_mut().insert("Origin",origin.parse()?);
        let (mut ws, _) = tokio::time::timeout(Duration::from_secs(5),tokio_tungstenite::connect_async(ws_request)).await??;
        ws.send(Message::Text(json!({"type":"authenticate","ticket":ticket["ticket"]}).to_string().into())).await?;
        for expected in ["terminal.attached", "terminal.output"] {
            let frame = tokio::time::timeout(Duration::from_secs(5),ws.next()).await?.ok_or("terminal ended")??;
            let Message::Text(text) = frame else { return Err("invalid terminal frame".into()); };
            let value: Value = serde_json::from_str(&text)?;
            if value["eventType"] != expected || value["sessionId"] != session.session_id || value["streamId"] != "fixture-terminal" { return Err("terminal frame scope mismatch".into()); }
            if expected == "terminal.output" && value["chunkBase64"] != "U1lOVEhFVElDX1RFUk1JTkFMX09VVFBVVAo=" { return Err("terminal output mismatch".into()); }
        }
        ws.close(None).await?;
        save(&root.join("ready.json"), &json!({"origin":format!("http://{address}"),"pid":std::process::id(),"hostId":"fixture-owner","sessionId":session.session_id,"ownerTokenFile":root.join("owner-token"),"stopFile":root.join("stop"),"expiresAfterSeconds":900,"adapter":"synthetic-counted","baselineCount":1,"nodeRuntimeStarted":false}))?;
        println!("COUNTED_SESSION_READY");
        let until = tokio::time::Instant::now() + Duration::from_secs(900);
        let mut command = 1_u8;
        while !root.join("stop").exists() && tokio::time::Instant::now() < until {
            let command_path = root.join(format!("rewrite-command-{command}.json"));
            if command <= 2 && command_path.exists() {
                let input: Value = serde_json::from_str(&private_file(&command_path)?)?;
                let obj = input.as_object().ok_or("invalid command")?;
                if obj.len() != 2 || input["seq"] != command { return Err("invalid command".into()); }
                let mode = match (command, input["mode"].as_str()) {
                    (1, Some("shorten")) => 1, (1, Some("enrich")) => 2,
                    (2, Some("identity")) => 0, _ => return Err("invalid command mode".into()),
                };
                let raw = service.list_history(&session.session_id).await.map_err(|_| "history unavailable")?;
                if raw.len() != 2 || calls.load(Ordering::SeqCst) != 2 { return Err("fixture not at two turns".into()); }
                let mut expected = serde_json::to_value(&raw)?;
                project_history(&mut expected, mode, &session.session_id)?;
                view.mode.store(mode, Ordering::SeqCst);
                let response = client.get(format!("{base}/api/v1/sessions/{}/history", session.session_id)).bearer_auth(token.trim()).header("Origin",origin).send().await?;
                if response.status() != reqwest::StatusCode::OK || response.json::<Value>().await? != expected { return Err("fixture HTTP projection mismatch".into()); }
                node.events.publish(pharos_api::ClientEvent::TurnCompleted { turn: raw[0].clone() });
                save(&root.join(format!("rewrite-ack-{command}.json")), &json!({"seq":command,"mode":input["mode"],"rawCount":raw.len(),"projectedCount":expected.as_array().unwrap().len(),"adapterCalls":calls.load(Ordering::SeqCst),"httpVerified":true}))?;
                command += 1;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if !root.join("stop").exists() { return Err::<(), Error>("fixture timeout".into()); }
        if command != 1 && command != 3 { return Err("fixture history view not restored".into()); }
        let report: Value = serde_json::from_str(&private_file(&root.join("browser-result.json"))?)?;
        let request_id = report["requestId"].as_str().filter(|s| !s.is_empty() && s.len() <= 128 && *s != "fixture-seed").ok_or("request id required")?;
        let receipt = service.request_receipt(&session.session_id, request_id).await.map_err(|_| "receipt unavailable")?;
        let history = service.list_history(&session.session_id).await.map_err(|_| "history unavailable")?;
        let count = calls.load(Ordering::SeqCst);
        let receipt_turn = &receipt["turn"];
        let expected_user = json!({"type":"userText","text":expected_prompt});
        let parts_match = receipt_turn["parts"].as_array().is_some_and(|parts| parts.iter().any(|p| p == &expected_user));
        let matching_turn = history.iter().filter(|t| t.turn_id == receipt_turn["turnId"].as_str().unwrap_or("")).count() == 1;
        let valid = receipt["sessionId"] == session.session_id && receipt["requestId"] == request_id && receipt["state"] == "terminal" && receipt_turn["status"] == "completed" && parts_match && matching_turn && history.len() == 2 && count == 2;
        save(&root.join("canonical-result.json"), &json!({"receipt":receipt,"historyCount":history.len(),"adapterCalls":count,"oneAdditionalEffect":count==2,"partsMatch":parts_match,"matchingTurn":matching_turn,"valid":valid}))?;
        if !valid { return Err("canonical check failed".into()); }
        Ok(())
    }.await;
    let _ = stop_tx.send(());
    let joined = matches!(tokio::time::timeout(Duration::from_secs(10), &mut server).await, Ok(Ok(Ok(()))));
    if !joined { server.abort(); let _ = server.await; }
    save(&root.join("shutdown.json"), &json!({"serverJoined":joined,"nodeRuntimeStarted":false}))?;
    outcome?; if !joined { return Err("server shutdown failed".into()); } Ok(())
}

#[cfg(test)]
mod history_view_tests {
    use super::*;
    #[test]
    fn projection_is_exactly_scoped_and_reversible() {
        let original = json!([
            {"sessionId":"s","turnId":"a","assistantText":["SYNTHETIC_ADAPTER_RESPONSE"]},
            {"sessionId":"s","turnId":"b","assistantText":["SYNTHETIC_ADAPTER_RESPONSE"]}
        ]);
        let mut shorter = original.clone();
        project_history(&mut shorter, 1, "s").unwrap();
        assert_eq!(shorter.as_array().unwrap().len(), 1);
        let mut enriched = original.clone();
        project_history(&mut enriched, 2, "s").unwrap();
        assert_eq!(enriched[1]["assistantText"][0], "SYNTHETIC_ADAPTER_RESPONSE_ENRICHED");
        assert_ne!(enriched, original);
        assert!(project_history(&mut original.clone(), 1, "foreign").is_err());
        assert!(project_history(&mut original.clone(), 3, "s").is_err());
        let mut restored = original.clone();
        project_history(&mut restored, 0, "s").unwrap();
        assert_eq!(restored, original);
    }
}
