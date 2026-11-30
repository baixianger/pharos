//! Actual router/discovery/SQLite contracts with synthetic local vendor files.
//! A registered remote descriptor is deliberately not a connected remote Host.
use axum::{Router, body::Body, http::Request};
use http_body_util::BodyExt;
use pharos_api::HostDescriptor;
use pharos_http::{
    AppState, EventBus, FakeSessionService, SqliteChatStore, api_router, hosts::HostRegistry,
};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use tower::ServiceExt;

fn fixture(root: &Path) -> Router {
    let events = EventBus::new(32);
    let hosts = Arc::new(HostRegistry::with_local_host());
    hosts.set_discovery_root(root);
    hosts.set_agent_override("local", vec![]);
    for (id, reachable) in [("peer", true), ("offline", false)] {
        hosts.upsert_host(HostDescriptor {
            host_id: id.into(),
            display_name: id.into(),
            hostname: None,
            platform: None,
            arch: None,
            roles: vec![],
            reachable,
            last_seen_at: None,
            is_this_host: false,
            agents: vec![],
        });
    }
    api_router(
        AppState::new(
            Arc::new(SqliteChatStore::open_in_memory().expect("owned chat store")),
            Arc::new(FakeSessionService::new(events.clone())),
            events,
        )
        .with_hosts(hosts),
    )
}

async fn get(app: &Router, path: &str) -> Value {
    let response = app
        .clone()
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn combined_owner_route_returns_a_snapshot_for_paged_reads() {
    let dir = tempfile::tempdir().unwrap();
    let app = fixture(dir.path());
    let path = "/api/v1/machines/local/sessions";
    let legacy = get(&app, path).await;
    assert!(legacy.get("snapshotId").is_none());
    let page = get(&app, &format!("{path}?archived=include&limit=1")).await;
    assert!(page["snapshotId"].as_str().is_some_and(|id| !id.is_empty()));
    assert!(page["asOf"].is_string());
    assert!(page["sourceComplete"].is_boolean());
    assert!(page["sessions"].as_array().unwrap().len() <= 1);
}

fn telemetry(root: &Path, sampled: Option<&str>, cpu: f64) {
    std::fs::create_dir_all(root.join(".pharos")).unwrap();
    std::fs::write(root.join(".pharos/usage.json"), json!({
        "providers":[{"id":"local-only-account","name":"Local fixture","installed":true,"loggedIn":true,"status":"connected","windows":[]}],
        "systemMetrics":{"cpuPercent":cpu,"sampledAt":sampled}
    }).to_string()).unwrap();
}

#[tokio::test]
async fn remote_requests_never_borrow_local_telemetry_or_report_fresh_empty_discovery() {
    let dir = tempfile::tempdir().unwrap();
    telemetry(dir.path(), Some("2026-11-17T00:00:00Z"), 77.0);
    let app = fixture(dir.path());
    for id in ["peer", "offline"] {
        let usage = get(&app, &format!("/api/v1/machines/{id}/usage?refresh=1")).await;
        assert_eq!(usage["machineId"], id);
        assert!(
            usage.get("systemMetrics").is_none(),
            "remote machine must never receive local hardware"
        );
        assert!(
            !usage["providers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["id"] == "local-only-account"),
            "local account data crossed machine identity"
        );
        assert_eq!(usage["observation"]["status"], "unavailable");
        let sessions = get(&app, &format!("/api/v1/machines/{id}/sessions")).await;
        assert_eq!(sessions["inventoryStale"], true);
        assert_eq!(sessions["observation"]["status"], "unavailable");
    }
}

#[tokio::test]
async fn telemetry_keeps_actual_sample_time_and_rejects_invalid_or_undated_values() {
    let dir = tempfile::tempdir().unwrap();
    telemetry(dir.path(), Some("2000-01-01T00:00:00Z"), 12.0);
    let app = fixture(dir.path());
    let old = get(&app, "/api/v1/machines/local/usage?refresh=1").await;
    assert_eq!(old["systemMetrics"]["sampledAt"], "2000-01-01T00:00:00Z");
    assert_eq!(old["systemMetrics"]["observation"]["status"], "stale");
    telemetry(dir.path(), None, 1234.0);
    let invalid = get(&app, "/api/v1/machines/local/usage?refresh=1").await;
    assert!(
        invalid["systemMetrics"].get("cpuPercent").is_none(),
        "invalid percentage must not be presented as hardware data"
    );
    assert!(
        invalid["systemMetrics"].get("sampledAt").is_none(),
        "reading an undated file must not stamp it as a new sample"
    );
    assert_eq!(
        invalid["systemMetrics"]["observation"]["status"],
        "unavailable"
    );
}

#[tokio::test]
async fn quota_units_survive_import_and_undated_balances_remain_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".pharos")).unwrap();
    let path = dir.path().join(".pharos/usage.json");
    let mut data = json!({"sampledAt":"2000-01-01T00:00:00Z", "providers":[{
        "id":"account","name":"Account","installed":false,"loggedIn":true,"status":"stale","balance":"$10.00",
        "windows":[{"label":"credits","usedAmount":5.0,"limitAmount":100.0,"unit":"credits"},
            {"label":"unlimited","unlimited":true}]
    }]});
    std::fs::write(&path, data.to_string()).unwrap();
    let app = fixture(dir.path());
    let body = get(&app, "/api/v1/machines/local/usage").await;
    assert_eq!(body["providers"][0]["windows"][0]["usedAmount"], 5.0);
    assert_eq!(body["providers"][0]["windows"][1]["unlimited"], true);
    assert_eq!(body["providers"][0]["balance"], "$10.00");
    assert!(body["providers"][0].get("sessionCount").is_none());
    data.as_object_mut().unwrap().remove("sampledAt");
    std::fs::write(&path, data.to_string()).unwrap();
    let unknown = get(&app, "/api/v1/machines/local/usage").await;
    assert!(unknown["providers"][0].get("balance").is_none());
    assert_eq!(unknown["providers"][0]["windows"], json!([]));
}

#[tokio::test]
async fn unreadable_provider_retains_cached_sessions_without_staling_other_providers() {
    let dir = tempfile::tempdir().unwrap();
    for (folder, text) in [
        (
            ".codex/sessions",
            r#"{"session_id":"known-codex","title":"Known Codex"}"#,
        ),
        (
            ".claude/projects",
            r#"{"sessionId":"known-claude","title":"Known Claude"}"#,
        ),
    ] {
        std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        std::fs::write(dir.path().join(folder).join("session.jsonl"), text).unwrap();
    }
    let app = fixture(dir.path());
    let initial = get(&app, "/api/v1/machines/local/sessions").await;
    assert_eq!(initial["sessions"].as_array().unwrap().len(), 2);
    std::fs::rename(
        dir.path().join(".codex/sessions"),
        dir.path().join(".codex/preserved-sessions"),
    )
    .unwrap();
    std::fs::write(dir.path().join(".codex/sessions"), "not a directory").unwrap();
    let failed = get(&app, "/api/v1/machines/local/sessions").await;
    assert_eq!(failed["inventoryStale"], true);
    let rows = failed["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "unreadable must retain known inventory");
    let codex = rows.iter().find(|s| s["agentType"] == "codex").unwrap();
    assert_eq!(codex["inventoryStale"], true);
    let claude = rows.iter().find(|s| s["agentType"] == "claude").unwrap();
    assert_ne!(
        claude["inventoryStale"], true,
        "unrelated provider must remain fresh"
    );
}

#[tokio::test]
async fn invalid_vendor_data_does_not_invent_a_resumable_session_from_its_filename() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = dir.path().join(".codex/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join("fabricated.jsonl"), "not JSON").unwrap();
    let app = fixture(dir.path());
    let response = get(&app, "/api/v1/machines/local/sessions").await;
    assert!(response["sessions"].as_array().unwrap().is_empty());
    assert_eq!(response["inventoryStale"], true);
}
