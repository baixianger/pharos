//! Actual HTTP client + Machines router, with a controlled Magpie wire peer.
//! Upstream gateway behavior is independently exercised in its pinned Go tests.
use axum::{
    Json, Router,
    body::Body,
    extract::State,
    http::{HeaderMap, Request, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
};
use http_body_util::BodyExt;
use pharos_http::{
    AppState, EventBus, FakeSessionService, SqliteChatStore, api_router, hosts::HostRegistry,
    magpie::MagpieQuotaClient,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tower::ServiceExt;

#[derive(Clone)]
struct WireState {
    reply: Arc<Mutex<(StatusCode, Value)>>,
    seen: Arc<Mutex<Vec<(String, bool)>>>,
}

async fn quota(State(state): State<WireState>, uri: Uri, headers: HeaderMap) -> Response {
    let authorized = headers
        .get("authorization")
        .is_some_and(|h| h == "Bearer synthetic-test-token");
    state
        .seen
        .lock()
        .unwrap()
        .push((uri.to_string(), authorized));
    let (status, body) = state.reply.lock().unwrap().clone();
    let mut response = (status, Json(body)).into_response();
    if status.is_redirection() {
        response
            .headers_mut()
            .insert("location", "/should-not-be-read".parse().unwrap());
    }
    response
}

struct Wire {
    url: String,
    state: WireState,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Wire {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Wire {
    async fn new(cards: Value) -> Self {
        let state = WireState {
            reply: Arc::new(Mutex::new((
                StatusCode::OK,
                json!({"object":"list","data":cards}),
            ))),
            seen: Arc::new(Mutex::new(Vec::new())),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .route("/v1/magpie/quotas", get(quota))
            .route("/should-not-be-read", get(quota))
            .with_state(state.clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self { url, state, task }
    }
    fn set(&self, status: StatusCode, body: Value) {
        *self.state.reply.lock().unwrap() = (status, body);
    }
    fn client(&self) -> MagpieQuotaClient {
        MagpieQuotaClient::new(&self.url, Some("synthetic-test-token")).unwrap()
    }
}

fn reading(at: &str) -> Value {
    json!({
        "provider":"codex", "name":"Codex account", "kind":"subscription", "plan":"Pro", "user":"fixture@example.invalid", "readAt":at,
        "windows":[{"name":"5 hours", "used":21.5,"remaining":78.5,"resetsAt":"2026-12-01T00:00:00Z"}]
    })
}
fn now() -> String {
    OffsetDateTime::now_utc().format(&Rfc3339).unwrap()
}
async fn read(app: &Router, path: &str) -> Value {
    let response = app
        .clone()
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn machines_reuses_magpie_without_refreshing_passive_reads_or_borrowing_foreign_accounts() {
    let old = "2000-01-01T00:00:00Z";
    let mut kept = reading(old);
    kept["asOf"] = json!(now()); // assembling a report must not freshen the reading
    kept["lastServedAt"] = json!(now());
    let mut foreign = reading(&now());
    foreign["from"] = json!("other-machine");
    foreign["user"] = json!("foreign-account@example.invalid");
    let wire = Wire::new(json!([kept, foreign])).await;
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".pharos")).unwrap();
    std::fs::write(
        root.path().join(".pharos/usage.json"),
        json!({"systemMetrics":{"cpuPercent":12.0,"sampledAt":now()}}).to_string(),
    )
    .unwrap();
    let hosts = Arc::new(HostRegistry::with_local_host().with_magpie(wire.client()));
    hosts.set_discovery_root(root.path());
    hosts.set_agent_override("local", vec![]);
    let mut peer = hosts.get_host("local").unwrap();
    peer.host_id = "peer".into();
    peer.is_this_host = false;
    hosts.upsert_host(peer);
    let events = EventBus::new(16);
    let app = api_router(
        AppState::new(
            Arc::new(SqliteChatStore::open_in_memory().unwrap()),
            Arc::new(FakeSessionService::new(events.clone())),
            events,
        )
        .with_hosts(hosts),
    );
    let remote = read(&app, "/api/v1/machines/peer/usage?refresh=1").await;
    assert!(!remote.to_string().contains("fixture@example.invalid"));
    assert!(wire.state.seen.lock().unwrap().is_empty());
    for refresh in [false, true] {
        let path = if refresh {
            "/api/v1/machines/local/usage?refresh=1"
        } else {
            "/api/v1/machines/local/usage"
        };
        let body = read(&app, path).await;
        let account = body["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["quotaKind"] == "subscription")
            .unwrap();
        assert_eq!(account["accountLabel"], "fixture@example.invalid");
        assert_eq!(account["observation"]["sampledAt"], old);
        assert_eq!(account["observation"]["status"], "stale");
        assert_eq!(account["windows"][0]["usedPercent"], 21.5);
        assert!(account.get("sessionCount").is_none());
        assert!(account.get("tokensUsed").is_none());
        assert!(!body.to_string().contains("foreign-account"));
    }
    assert_eq!(
        *wire.state.seen.lock().unwrap(),
        vec![
            ("/v1/magpie/quotas?kept=1".into(), true),
            ("/v1/magpie/quotas".into(), true)
        ]
    );
}

#[tokio::test]
async fn quota_units_unlimited_wallet_and_text_are_not_fake_zero_percentages() {
    let mut card = reading(&now());
    card["kind"] = json!("balance");
    card["balance"] = json!("$12.00");
    card["windows"] = json!([
        {"name":"counted", "used":12.5,"amount":12.5,"limit":100.0,"unit":"credits","pool":"shared","lane":"daily"},
        {"name":"zero credits","used":0,"limit":100.0,"unit":"credits"},
        {"name":"unlimited","used":0,"remaining":100,"unlimited":true},
        {"name":"wallet","used":0,"balance":12.0,"unit":"USD"},
        {"name":"text only","used":0,"text":true,"display":"Vendor reports no numeric count"}
    ]);
    let wire = Wire::new(json!([card])).await;
    let rows = wire.client().read(false).await;
    let body = serde_json::to_value(&rows[0]).unwrap();
    assert_eq!(body["balance"], "$12.00");
    assert_eq!(body["windows"][0]["usedAmount"], 12.5);
    assert_eq!(body["windows"][0]["sharedPool"], "shared");
    assert_eq!(body["windows"][1]["usedAmount"], 0.0);
    assert_eq!(body["windows"][2]["unlimited"], true);
    assert_eq!(body["windows"][3]["balance"], 12.0);
    for window in &body["windows"].as_array().unwrap()[2..] {
        assert!(window.get("usedPercent").is_none());
    }
}

#[tokio::test]
async fn gateway_failure_keeps_old_samples_but_revoked_access_clears_account_cards() {
    let at = now();
    let wire = Wire::new(json!([reading(&at)])).await;
    let client = wire.client();
    assert_eq!(
        client.read(false).await[0].windows[0].used_percent,
        Some(21.5)
    );
    wire.set(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({"error":"raw-secret-must-not-be-reflected"}),
    );
    let cached = serde_json::to_value(client.read(false).await).unwrap();
    assert_eq!(cached[0]["observation"]["status"], "stale");
    assert_eq!(cached[0]["observation"]["sampledAt"], at);
    assert_eq!(cached[0]["windows"][0]["usedPercent"], 21.5);
    assert!(!cached.to_string().contains("raw-secret"));
    wire.set(StatusCode::UNAUTHORIZED, json!({"error":"revoked"}));
    let refused = serde_json::to_value(client.read(true).await).unwrap();
    assert_eq!(refused[0]["observation"]["status"], "unavailable");
    assert!(!refused.to_string().contains("fixture@example.invalid"));
    assert_eq!(refused[0]["windows"], json!([]));
    assert!(
        wire.state
            .seen
            .lock()
            .unwrap()
            .iter()
            .all(|(_, authenticated)| *authenticated),
        "configured credentials must never fall back to anonymous access"
    );
}

#[tokio::test]
async fn bad_times_and_provider_errors_do_not_expose_quota_or_raw_vendor_errors() {
    let wire = Wire::new(json!([])).await;
    let client = wire.client();
    for at in [None, Some("not-a-date"), Some("2999-01-01T00:00:00Z")] {
        let mut card = reading(at.unwrap_or(""));
        if at.is_none() {
            card.as_object_mut().unwrap().remove("readAt");
        }
        wire.set(StatusCode::OK, json!({"object":"list","data":[card]}));
        let rows = client.read(false).await;
        assert_eq!(rows[0].observation.as_ref().unwrap().status, "unavailable");
        assert!(rows[0].windows.is_empty());
        assert!(
            serde_json::to_value(&rows[0])
                .unwrap()
                .get("loggedIn")
                .is_none(),
            "unavailable quota cannot prove an account is signed out"
        );
    }
    let mut card = reading(&now());
    card["error"] = json!("HTTP 401 bearer raw-secret-must-not-be-reflected");
    wire.set(StatusCode::OK, json!({"object":"list","data":[card]}));
    let body = serde_json::to_value(client.read(false).await).unwrap();
    assert!(body[0]["windows"].as_array().unwrap().is_empty());
    assert!(body[0].get("loggedIn").is_none());
    assert!(!body.to_string().contains("raw-secret"));
}

#[tokio::test]
async fn partial_quota_fields_and_recent_retained_readings_are_explicit() {
    let at = now();
    let mut card = reading(&at);
    card["asOf"] = json!(at);
    let wire = Wire::new(json!([card])).await;
    let client = wire.client();
    let rows = client.read(false).await;
    assert_eq!(
        rows[0].observation.as_ref().unwrap().status,
        "stale",
        "asOf is an upstream retained reading, even when young"
    );
    let mut bad_window = reading(&now());
    bad_window["windows"][0]["resetsAt"] = json!("malformed-reset");
    wire.set(StatusCode::OK, json!({"object":"list","data":[bad_window]}));
    let rows = client.read(false).await;
    assert_eq!(rows[0].observation.as_ref().unwrap().status, "partial");
    assert!(rows[0].windows[0].resets_at.is_none());
    assert_eq!(rows[0].windows[0].used_percent, Some(21.5));
}

#[tokio::test]
async fn redirects_oversized_responses_and_missing_lists_are_unavailable() {
    let wire = Wire::new(json!([])).await;
    let client = wire.client();
    for (status, body, reason) in [
        (
            StatusCode::TEMPORARY_REDIRECT,
            json!({}),
            "magpie_gateway_http_error",
        ),
        (
            StatusCode::OK,
            json!({"wrong":"shape"}),
            "magpie_invalid_quota_response",
        ),
        (
            StatusCode::OK,
            json!({"data":"x".repeat(512*1024+1)}),
            "magpie_response_too_large",
        ),
    ] {
        wire.set(status, body);
        let rows = client.read(false).await;
        assert_eq!(
            rows[0].observation.as_ref().unwrap().reason.as_deref(),
            Some(reason)
        );
        assert!(rows[0].windows.is_empty());
    }
    assert_eq!(wire.state.seen.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn configuration_never_sends_local_credentials_to_an_arbitrary_url() {
    for url in [
        "http://example.invalid",
        "http://127.0.0.1/token?secret=x",
        "http://user:password@localhost",
        "http://localhost/#fragment",
    ] {
        assert!(MagpieQuotaClient::new(url, Some("synthetic-test-token")).is_err());
    }
    assert!(MagpieQuotaClient::new("http://localhost:3425", Some("")).is_err());
    let client =
        MagpieQuotaClient::new("http://localhost:3425", Some("synthetic-test-token")).unwrap();
    assert!(!format!("{client:?}").contains("synthetic-test-token"));
}

#[tokio::test]
async fn owning_loopback_client_can_use_magpies_documented_keyless_mode() {
    let wire = Wire::new(json!([reading(&now())])).await;
    let client = MagpieQuotaClient::new(&wire.url, None).unwrap();
    assert_eq!(
        client.read(false).await[0].windows[0].used_percent,
        Some(21.5)
    );
    assert_eq!(
        *wire.state.seen.lock().unwrap(),
        vec![("/v1/magpie/quotas?kept=1".into(), false)]
    );
    assert!(MagpieQuotaClient::new("http://example.invalid", None).is_err());
}
