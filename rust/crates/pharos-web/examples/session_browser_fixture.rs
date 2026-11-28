use std::{path::PathBuf, sync::Arc};
use axum::{extract::State, routing::post, Json};
use pharos_api::{ClientEvent, SendSessionMessageRequest};
use pharos_http::{build_node_state, NodeOptions, services::{FakeSessionService, SessionAdapterChoice, SessionService}};
use pharos_web::auth::{with_node_browser_streams, AuthToken};

#[derive(Clone)]
struct Fixture { sessions: Arc<FakeSessionService>, events: pharos_http::services::EventBus }
async fn advance(State(fixture): State<Fixture>) -> Json<serde_json::Value> {
    fixture.sessions.send_message("fake-session-1", SendSessionMessageRequest { text: "SYNTHETIC_SECOND_SNAPSHOT".into(), request_id: Some("fixture-advance".into()) }).await.unwrap();
    std::fs::write("/private/tmp/pharos-synthetic-node-acceptance-20261124-0120/advanced", b"synthetic only").unwrap();
    let summary = fixture.sessions.get_session("fake-session-1").await.unwrap();
    for _ in 0..2048 { fixture.events.publish(ClientEvent::SessionUpdated { session: summary.clone() }); }
    Json(serde_json::json!({"ok":true}))
}
#[tokio::main]
async fn main() {
    let root = PathBuf::from("/private/tmp/pharos-synthetic-node-acceptance-20261124-0120");
    std::fs::create_dir_all(root.join("discovery")).unwrap();
    let identity = pharos_mesh::MeshNodeIdentity { device_id: "fake-host".into(), display_name: "Synthetic Fixture".into(), trust_group_id: "fixture".into(), membership_epoch: 1, signing_public_key_b64: String::new(), roles: vec!["session-host".into()] };
    let mut node = build_node_state(NodeOptions { data_dir: root.clone(), identity, session_adapter: SessionAdapterChoice::None }).unwrap();
    node.hosts.set_discovery_root(root.join("discovery"));
    let fake = Arc::new(FakeSessionService::new(node.events.clone()));
    fake.send_message("fake-session-1", SendSessionMessageRequest { text: "SYNTHETIC_INITIAL_HISTORY".into(), request_id: Some("fixture-seed".into()) }).await.unwrap();
    if root.join("advanced").exists() { fake.send_message("fake-session-1", SendSessionMessageRequest { text: "SYNTHETIC_SECOND_SNAPSHOT".into(), request_id: Some("fixture-advance".into()) }).await.unwrap(); }
    node.sessions = fake.clone();
    let snapshot = serde_json::from_value(serde_json::json!({
      "schemaVersion":1, "sessionId":"fake-session-1", "revision":1,
      "generatedAt":"2026-11-24T00:00:00Z", "adapterKind":"dsh", "capabilities":[],
      "sections":{"terminal":{"sessions":[{"id":"fixture-terminal","title":"Fixture terminal","state":"exited"}],"recentCommands":[],"truncated":false}}
    })).unwrap();
    node.surfaces.store().unwrap().write_snapshot(&snapshot).unwrap();
    node.surfaces.append_terminal("fake-session-1", "fixture-terminal", b"SYNTHETIC_TERMINAL_OUTPUT\n").unwrap();
    let fixture = Fixture { sessions: fake, events: node.events.clone() };
    let app = with_node_browser_streams(pharos_http::node_router(node.clone()), AuthToken::new("owner").unwrap(), node, "http://127.0.0.1:43126").unwrap()
        .route("/__fixture/advance", post(advance).with_state(fixture));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:43127").await.unwrap();
    println!("synthetic node ready on 127.0.0.1:43127");
    axum::serve(listener, app).await.unwrap();
}
