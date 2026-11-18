//! Router + actual SQLite cache with controlled owner transports. These are
//! application integration tests, not Iroh or physical two-host acceptance.
use async_trait::async_trait;
use axum::{Router, body::Body, http::Request};
use http_body_util::BodyExt;
use pharos_api::HostDescriptor;
use pharos_http::{
    AppState, EventBus, FakeSessionService, SqliteChatStore, api_router,
    hosts::HostRegistry,
    machine_remote::{
        MachineObservationHub, MachinePeerBinding, RemoteMachineFault, RemoteMachineSource,
    },
};
use pharos_protocol::host_machine::{
    HostMachineQuery, HostMachineQueryRequest, HostMachineQueryResponse,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tower::ServiceExt;

const SAMPLE: &str = "2000-01-01T00:00:00Z";
struct Source {
    binding: MachinePeerBinding,
    mode: AtomicUsize,
    calls: Mutex<Vec<HostMachineQuery>>,
}
impl Source {
    fn new(owner: &str, endpoint: &str, epoch: u64) -> Self {
        Self {
            binding: MachinePeerBinding {
                owner: owner.into(),
                endpoint: endpoint.into(),
                trust_group: "group".into(),
                epoch,
            },
            mode: AtomicUsize::new(0),
            calls: Mutex::new(vec![]),
        }
    }
}
#[async_trait]
impl RemoteMachineSource for Source {
    fn binding(&self) -> &MachinePeerBinding {
        &self.binding
    }
    async fn query(
        &self,
        request: HostMachineQueryRequest,
    ) -> Result<HostMachineQueryResponse, RemoteMachineFault> {
        self.calls.lock().unwrap().push(request.query.clone());
        let mode = self.mode.load(Ordering::SeqCst);
        match mode {
            1 => return Err(RemoteMachineFault::Unreachable),
            2 => return Err(RemoteMachineFault::Refused),
            4 => return Err(RemoteMachineFault::Unavailable),
            6 => return std::future::pending().await,
            _ => {}
        }
        let owner = &self.binding.owner;
        let observation =
            json!({"status":"available","source":"owning-host-fixture","sampledAt":SAMPLE});
        let data = match request.query {
            HostMachineQuery::Sessions {} => json!({"type":"sessions","machineId":owner,
                "observation":observation,"inventoryStale":false,"staleProviders":[],"sessions":[{
                    "sessionId":"s1","machineId":owner,"agentType":"cursor-acp","workspacePath":"/remote/project",
                    "title":"Owner session","status":"idle","updatedAt":SAMPLE,"avatarSeed":"s1",
                    "provenance":"discovered","nativeId":"native-1","resumeCommand":"agent --resume native-1"}]}),
            HostMachineQuery::Usage { .. } => json!({"type":"usage","snapshot":{
                "machineId":owner,"displayName":"Remote","reachable":true,"updatedAt":SAMPLE,
                "observation":{"status":"available","source":"owning-host-usage"},
                "providers":[{"id":"remote-account","name":"Remote account","installed":true,"status":"connected",
                    "loggedIn":true,"observation":observation,"windows":[{"label":"Requests","usedAmount":3.0,"limitAmount":10.0,"unit":"requests"}]}],
                "systemMetrics":{"cpuPercent":12.0,"cpuSampleWindowMs":250,"sampledAt":SAMPLE,"observation":observation}
            }}),
        };
        let mut value = json!({"payloadVersion":1,"hostDeviceId":owner,"data":data});
        if mode == 3 {
            value["hostDeviceId"] = json!("forged-owner");
        }
        if mode == 7 && value["data"]["type"] == "usage" {
            value["data"]["snapshot"]["displayName"] = json!("x".repeat(17 * 1024 * 1024));
        }
        if mode == 5 && value["data"]["type"] == "usage" {
            value["data"]["snapshot"]["providers"][0]["error"] =
                json!("DO_NOT_REFLECT_PROVIDER_DETAIL");
            value["data"]["snapshot"]["systemMetrics"]["sampledAt"] = json!("2999-01-01T00:00:00Z");
            value["data"]["snapshot"]["systemMetrics"]["observation"]["sampledAt"] =
                json!("2999-01-01T00:00:00Z");
            value["data"]["snapshot"]["providers"][0]
                .as_object_mut()
                .unwrap()
                .remove("observation");
        }
        if (8..=10).contains(&mode) && value["data"]["type"] == "sessions" {
            let at = match mode {
                9 => SAMPLE.to_string(),
                10 => "2999-01-01T00:00:00Z".into(),
                _ => time::OffsetDateTime::now_utc()
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap(),
            };
            value["data"]["observation"] = json!({"status":"partial","source":"magpie_session_library","sampledAt":at,"reason":"upstream_listing_does_not_report_provider_health"});
            value["data"]["inventoryStale"] = json!(true);
            value["data"]["staleProviders"] = json!(["cursor-acp"]);
        }
        if (11..=13).contains(&mode) && value["data"]["type"] == "usage" {
            let mut observation = json!({"status":"unavailable","source":"magpie_account_quota","reason":"native_sign_in_unavailable"});
            if mode == 12 {
                observation["sampledAt"] = json!("2999-01-01T00:00:00Z");
            }
            if mode == 13 {
                observation["sampledAt"] = json!("invalid-time");
            }
            value["data"]["snapshot"]["providers"][0]["observation"] = observation;
            value["data"]["snapshot"]["providers"][0]["balance"] = json!("must be cleared");
            value["data"]["snapshot"]["providers"][0]["tokensUsed"] = json!(99);
        }
        Ok(serde_json::from_value(value).unwrap())
    }
}

#[tokio::test]
async fn partial_inventory_keeps_owner_reason_without_hiding_aged_or_invalid_source_times() {
    let dir = tempfile::tempdir().unwrap();
    let source = Arc::new(Source::new("owner-b", "endpoint-b", 1));
    let (app, _) = fixture(
        &dir.path().join("cache.sqlite3"),
        dir.path(),
        vec![source.clone()],
    );
    for (mode, status, reason) in [
        (
            8,
            "partial",
            "upstream_listing_does_not_report_provider_health",
        ),
        (9, "stale", "sample_older_than_60_seconds"),
        (10, "unavailable", "sample_time_in_future"),
    ] {
        source.mode.store(mode, Ordering::SeqCst);
        let (code, value) = get(&app, "/api/v1/machines/owner-b/sessions").await;
        assert_eq!(code, 200);
        assert_eq!(value["observation"]["status"], status);
        assert_eq!(value["observation"]["reason"], reason);
        assert!(value["inventoryStale"].as_bool().unwrap());
    }
}

fn fixture(
    db: &Path,
    root: &Path,
    sources: Vec<Arc<dyn RemoteMachineSource>>,
) -> (Router, Arc<HostRegistry>) {
    let hosts = Arc::new(HostRegistry::with_local_host());
    hosts.set_discovery_root(root);
    hosts.set_agent_override("local", vec![]);
    for source in &sources {
        let id = source.binding().owner.clone();
        hosts.upsert_host(HostDescriptor {
            host_id: id.clone(),
            display_name: id,
            hostname: None,
            platform: None,
            arch: None,
            roles: vec![],
            reachable: false,
            last_seen_at: None,
            is_this_host: false,
            agents: vec![],
        });
    }
    hosts
        .set_remote_observations(Arc::new(MachineObservationHub::open(db, sources).unwrap()))
        .unwrap();
    let events = EventBus::new(32);
    let state = AppState::new(
        Arc::new(SqliteChatStore::open_in_memory().unwrap()),
        Arc::new(FakeSessionService::new(events.clone())),
        events,
    )
    .with_hosts(hosts.clone());
    (api_router(state), hosts)
}
async fn get(app: &Router, path: &str) -> (u16, Value) {
    let response = app
        .clone()
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    (
        status,
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap(),
    )
}

#[tokio::test]
async fn router_selects_one_owner_and_preserves_samples_and_discovered_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let b = Arc::new(Source::new("owner-b", "endpoint-b", 1));
    let c = Arc::new(Source::new("owner-c", "endpoint-c", 1));
    c.mode.store(1, Ordering::SeqCst);
    let (app, hosts) = fixture(
        &dir.path().join("cache.sqlite3"),
        dir.path(),
        vec![b.clone(), c.clone()],
    );
    let (status, usage) = get(&app, "/api/v1/machines/owner-b/usage?refresh=1").await;
    assert_eq!(status, 200);
    assert_eq!(usage["systemMetrics"]["cpuPercent"], 12.0);
    assert_eq!(usage["systemMetrics"]["sampledAt"], SAMPLE);
    assert_eq!(usage["providers"][0]["windows"][0]["unit"], "requests");
    assert!(usage["providers"][0].get("sessionCount").is_none());
    let (status, inventory) = get(&app, "/api/v1/machines/owner-b/sessions").await;
    assert_eq!(status, 200);
    assert_eq!(inventory["sessions"][0]["sessionId"], "peer:owner-b:s1");
    assert_eq!(inventory["sessions"][0]["nativeId"], "native-1");
    assert_eq!(inventory["sessions"][0]["provenance"], "discovered");
    assert!(hosts.get_host("owner-b").unwrap().reachable);
    assert!(!hosts.get_host("owner-c").unwrap().reachable);
    assert!(hosts.get_host("owner-b").unwrap().last_seen_at.is_some());
    assert_eq!(
        *b.calls.lock().unwrap(),
        vec![
            HostMachineQuery::Usage { refresh: true },
            HostMachineQuery::Sessions {}
        ]
    );
    assert!(c.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn disconnect_restart_and_reconnect_retain_only_that_owners_old_samples() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("cache.sqlite3");
    let b = Arc::new(Source::new("owner-b", "endpoint-b", 1));
    let (app, hosts) = fixture(&db, dir.path(), vec![b.clone()]);
    get(&app, "/api/v1/machines/owner-b/usage").await;
    get(&app, "/api/v1/machines/owner-b/sessions").await;
    let seen = hosts.get_host("owner-b").unwrap().last_seen_at;
    b.mode.store(1, Ordering::SeqCst);
    let (_, old) = get(&app, "/api/v1/machines/owner-b/usage").await;
    assert_eq!(old["reachable"], false);
    assert_eq!(old["providers"][0]["status"], "unreachable");
    assert_eq!(old["systemMetrics"]["cpuPercent"], 12.0);
    assert_eq!(old["systemMetrics"]["cpuSampleWindowMs"], 250);
    assert_eq!(old["updatedAt"], SAMPLE);
    assert_eq!(old["systemMetrics"]["sampledAt"], SAMPLE);
    assert_eq!(old["systemMetrics"]["observation"]["status"], "stale");
    assert_eq!(hosts.get_host("owner-b").unwrap().last_seen_at, seen);
    drop(app);
    drop(hosts);
    let (app, hosts) = fixture(&db, dir.path(), vec![b.clone()]);
    assert!(!hosts.get_host("owner-b").unwrap().reachable);
    assert_eq!(hosts.get_host("owner-b").unwrap().last_seen_at, seen);
    let (_, old) = get(&app, "/api/v1/machines/owner-b/sessions").await;
    assert_eq!(old["sessions"][0]["nativeId"], "native-1");
    assert_eq!(old["inventoryStale"], true);
    b.mode.store(0, Ordering::SeqCst);
    get(&app, "/api/v1/machines/owner-b/usage").await;
    assert!(hosts.get_host("owner-b").unwrap().reachable);
}

#[tokio::test]
async fn cache_authority_does_not_survive_a_changed_endpoint_or_membership_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("cache.sqlite3");
    let (app, hosts) = fixture(
        &db,
        dir.path(),
        vec![Arc::new(Source::new("owner-b", "old", 1))],
    );
    get(&app, "/api/v1/machines/owner-b/usage").await;
    drop(app);
    drop(hosts);
    for (endpoint, epoch) in [("new", 1), ("old", 2)] {
        let b = Arc::new(Source::new("owner-b", endpoint, epoch));
        b.mode.store(1, Ordering::SeqCst);
        let (app, hosts) = fixture(&db, dir.path(), vec![b]);
        let (_, body) = get(&app, "/api/v1/machines/owner-b/usage").await;
        assert!(body.get("systemMetrics").is_none());
        assert_eq!(body["providers"], json!([]));
        assert!(hosts.get_host("owner-b").unwrap().last_seen_at.is_none());
    }
}

#[tokio::test]
async fn refused_or_forged_responses_clear_both_inventory_and_usage_caches() {
    for mode in [2, 3, 7] {
        let dir = tempfile::tempdir().unwrap();
        let b = Arc::new(Source::new("owner-b", "endpoint-b", 1));
        let c = Arc::new(Source::new("owner-c", "endpoint-c", 1));
        let (app, _) = fixture(
            &dir.path().join("cache.sqlite3"),
            dir.path(),
            vec![b.clone(), c.clone()],
        );
        get(&app, "/api/v1/machines/owner-b/usage").await;
        get(&app, "/api/v1/machines/owner-b/sessions").await;
        get(&app, "/api/v1/machines/owner-c/usage").await;
        c.mode.store(1, Ordering::SeqCst);
        b.mode.store(mode, Ordering::SeqCst);
        let (status, _) = get(&app, "/api/v1/machines/owner-b/usage").await;
        assert_eq!(status, if mode == 2 { 403 } else { 502 });
        b.mode.store(1, Ordering::SeqCst);
        let (_, usage) = get(&app, "/api/v1/machines/owner-b/usage").await;
        let (_, inventory) = get(&app, "/api/v1/machines/owner-b/sessions").await;
        assert!(usage.get("systemMetrics").is_none());
        assert_eq!(inventory["sessions"], json!([]));
        assert_eq!(inventory["observation"]["status"], "unavailable");
        let (_, unaffected) = get(&app, "/api/v1/machines/owner-c/usage").await;
        assert_eq!(unaffected["machineId"], "owner-c");
        assert_eq!(unaffected["systemMetrics"]["cpuPercent"], 12.0);
    }
}

#[tokio::test]
async fn undated_or_future_remote_values_are_unavailable_without_local_fallback() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".pharos")).unwrap();
    std::fs::write(
        dir.path().join(".pharos/usage.json"),
        r#"{"systemMetrics":{"cpuPercent":99,"sampledAt":"2000-01-01T00:00:00Z"}}"#,
    )
    .unwrap();
    let b = Arc::new(Source::new("owner-b", "endpoint-b", 1));
    b.mode.store(5, Ordering::SeqCst);
    let (app, hosts) = fixture(&dir.path().join("cache.sqlite3"), dir.path(), vec![b]);
    let (_, usage) = get(&app, "/api/v1/machines/owner-b/usage").await;
    assert!(usage["systemMetrics"].get("cpuPercent").is_none());
    assert_eq!(usage["systemMetrics"]["sampledAt"], "2999-01-01T00:00:00Z");
    assert_eq!(
        usage["systemMetrics"]["observation"]["status"],
        "unavailable"
    );
    assert_eq!(usage["providers"][0]["windows"], json!([]));
    assert!(usage["providers"][0].get("loggedIn").is_none());
    assert!(!usage.to_string().contains("DO_NOT_REFLECT_PROVIDER_DETAIL"));
    assert!(hosts.get_host("owner-b").unwrap().reachable);
}

#[tokio::test]
async fn an_owner_backend_error_retains_old_data_without_claiming_disconnect() {
    let dir = tempfile::tempdir().unwrap();
    let b = Arc::new(Source::new("owner-b", "endpoint-b", 1));
    let (app, hosts) = fixture(
        &dir.path().join("cache.sqlite3"),
        dir.path(),
        vec![b.clone()],
    );
    get(&app, "/api/v1/machines/owner-b/usage").await;
    b.mode.store(4, Ordering::SeqCst);
    let (status, usage) = get(&app, "/api/v1/machines/owner-b/usage").await;
    assert_eq!(status, 200);
    assert_eq!(usage["reachable"], true);
    assert_eq!(usage["providers"][0]["status"], "stale");
    assert_eq!(usage["systemMetrics"]["sampledAt"], SAMPLE);
    assert_eq!(
        usage["systemMetrics"]["observation"]["reason"],
        "owner_data_unavailable"
    );
    assert!(hosts.get_host("owner-b").unwrap().reachable);
}

#[tokio::test]
async fn a_stuck_owner_times_out_without_blocking_another_owner() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let b = Arc::new(Source::new("owner-b", "endpoint-b", 1));
    b.mode.store(6, Ordering::SeqCst);
    let c = Arc::new(Source::new("owner-c", "endpoint-c", 1));
    let (app, _) = fixture(
        &dir.path().join("cache.sqlite3"),
        dir.path(),
        vec![b.clone(), c],
    );
    let request_app = app.clone();
    let hanging =
        tokio::spawn(async move { get(&request_app, "/api/v1/machines/owner-b/usage").await });
    tokio::time::timeout(Duration::from_secs(1), async {
        while b.calls.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let (status, available) = tokio::time::timeout(
        Duration::from_secs(1),
        get(&app, "/api/v1/machines/owner-c/usage"),
    )
    .await
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(available["systemMetrics"]["cpuPercent"], 12.0);
    let (status, unavailable) = tokio::time::timeout(
        pharos_http::machine_remote::MACHINE_QUERY_TIMEOUT + Duration::from_secs(2),
        hanging,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(unavailable["observation"]["status"], "unavailable");
}

#[tokio::test]
async fn a_corrupt_cached_observation_is_an_error_not_a_fresh_empty_inventory() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("cache.sqlite3");
    let b = Arc::new(Source::new("owner-b", "endpoint-b", 1));
    let (app, _) = fixture(&db, dir.path(), vec![b.clone()]);
    get(&app, "/api/v1/machines/owner-b/sessions").await;
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("UPDATE machine_observations SET body='invalid JSON'", [])
        .unwrap();
    b.mode.store(1, Ordering::SeqCst);
    let (status, _) = get(&app, "/api/v1/machines/owner-b/sessions").await;
    assert_eq!(status, 500);
}

#[tokio::test]
async fn unavailable_native_source_reason_survives_transport_without_hiding_invalid_times_or_values()
 {
    let dir = tempfile::tempdir().unwrap();
    let source = Arc::new(Source::new("owner-b", "endpoint-b", 1));
    let (app, hosts) = fixture(
        &dir.path().join("cache.sqlite3"),
        dir.path(),
        vec![source.clone()],
    );
    for (mode, reason) in [
        (11, "native_sign_in_unavailable"),
        (12, "sample_time_in_future"),
        (13, "sample_time_missing_or_invalid"),
    ] {
        source.mode.store(mode, Ordering::SeqCst);
        let (code, value) = get(&app, "/api/v1/machines/owner-b/usage").await;
        assert_eq!(code, 200);
        assert!(hosts.get_host("owner-b").unwrap().reachable);
        let provider = &value["providers"][0];
        assert_eq!(provider["observation"]["status"], "unavailable");
        assert_eq!(provider["observation"]["reason"], reason);
        assert_eq!(provider["windows"], json!([]));
        assert!(provider.get("balance").is_none());
        assert!(provider.get("tokensUsed").is_none());
        assert!(provider.get("loggedIn").is_none());
    }
}
