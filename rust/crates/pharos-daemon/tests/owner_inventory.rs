//! Owner-authorized inventory paging; synthetic local Session records only.
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use pharos_api::{LIFECYCLE_VERSION, SessionLifecycleAction, SessionLifecycleRequest};
use pharos_http::{
    NodeOptions,
    services::{CreateSessionRequest, FakeSessionService, SessionAdapterChoice, SessionService},
};
use std::{collections::HashSet, sync::Arc};
use tower::ServiceExt;

#[tokio::test]
async fn owner_inventory_pages_archive_and_preserves_changed_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let identity =
        pharos_mesh::load_or_init_node_control(root.path(), "inventory-fixture").unwrap();
    let host_id = identity.device_id.clone();
    let mut node = pharos_http::build_node_state(NodeOptions {
        data_dir: root.path().to_path_buf(),
        identity,
        session_adapter: SessionAdapterChoice::None,
    })
    .unwrap();
    node.hosts
        .set_discovery_root(root.path().join("empty-scan"));
    let fake = Arc::new(FakeSessionService::new(node.events.clone()));
    for _ in 0..2001 {
        fake.create_session(CreateSessionRequest {
            workspace_path: "/fixture".into(),
            host_id: Some(host_id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    }
    fake.archive_session(
        "fake-session-2",
        SessionLifecycleRequest {
            payload_version: LIFECYCLE_VERSION,
            session_id: "fake-session-2".into(),
            action: SessionLifecycleAction::Archive,
            idempotency_key: "archive-fixture".into(),
            stop_activity: false,
            confirm_session_id: None,
        },
    )
    .await
    .unwrap();
    node.sessions = fake.clone();
    let app = pharos_daemon::auth::with_node_owner_auth(
        pharos_http::node_router(node),
        pharos_daemon::AuthToken::new("fixture-owner").unwrap(),
    );
    let get = |uri: String, owner: bool| {
        let mut req = Request::builder().uri(uri);
        if owner {
            req = req.header("authorization", "Bearer fixture-owner");
        }
        req.body(Body::empty()).unwrap()
    };
    let base = format!("/api/v1/machines/{host_id}/sessions");
    let unauthorized = app
        .clone()
        .oneshot(get(format!("{base}?archived=include&limit=200"), false))
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    let only = app
        .clone()
        .oneshot(get(format!("{base}?archived=only&limit=200"), true))
        .await
        .unwrap();
    assert_eq!(only.status(), StatusCode::OK);
    let archived: serde_json::Value =
        serde_json::from_slice(&to_bytes(only.into_body(), 1_000_000).await.unwrap()).unwrap();
    assert_eq!(archived["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(archived["sessions"][0]["sessionId"], "fake-session-2");
    assert!(archived["sessions"][0]["archived"].as_bool().unwrap());
    let mut cursor = None;
    let mut seen = HashSet::new();
    let mut snapshot = None;
    loop {
        let uri = format!(
            "{base}?archived=include&limit=200{}",
            cursor
                .as_ref()
                .map(|c| format!("&cursor={c}"))
                .unwrap_or_default()
        );
        let response = app.clone().oneshot(get(uri, true)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let page: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1_000_000).await.unwrap())
                .unwrap();
        let id = page["snapshotId"].as_str().unwrap();
        if let Some(expected) = &snapshot {
            assert_eq!(expected, id);
        } else {
            snapshot = Some(id.to_owned());
        }
        for session in page["sessions"].as_array().unwrap() {
            assert!(seen.insert(session["sessionId"].as_str().unwrap().to_owned()));
        }
        cursor = page["nextCursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 2001);
    assert!(seen.contains("fake-session-2"));
    let first = app
        .clone()
        .oneshot(get(format!("{base}?archived=hide&limit=1"), true))
        .await
        .unwrap();
    let page: serde_json::Value =
        serde_json::from_slice(&to_bytes(first.into_body(), 1_000_000).await.unwrap()).unwrap();
    let cursor = page["nextCursor"].as_str().unwrap();
    let wrong_filter = app
        .clone()
        .oneshot(get(
            format!("{base}?archived=include&limit=1&cursor={cursor}"),
            true,
        ))
        .await
        .unwrap();
    assert_eq!(wrong_filter.status(), StatusCode::CONFLICT);
    let created = fake
        .create_session(CreateSessionRequest {
            workspace_path: "/fixture".into(),
            host_id: Some(host_id),
            ..Default::default()
        })
        .await
        .unwrap();
    let changed = app
        .clone()
        .oneshot(get(
            format!("{base}?archived=hide&limit=1&cursor={cursor}"),
            true,
        ))
        .await
        .unwrap();
    assert_eq!(changed.status(), StatusCode::OK);
    let old_page: serde_json::Value =
        serde_json::from_slice(&to_bytes(changed.into_body(), 1_000_000).await.unwrap()).unwrap();
    assert_eq!(old_page["snapshotId"], page["snapshotId"]);
    assert!(
        old_page["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["sessionId"].as_str() != Some(created.session_id.as_str()))
    );
    let mut next = None;
    let mut fresh_seen = HashSet::new();
    loop {
        let uri = format!(
            "{base}?archived=hide&limit=200{}",
            next.as_ref()
                .map(|c| format!("&cursor={c}"))
                .unwrap_or_default()
        );
        let response = app.clone().oneshot(get(uri, true)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let page: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1_000_000).await.unwrap())
                .unwrap();
        for session in page["sessions"].as_array().unwrap() {
            assert!(fresh_seen.insert(session["sessionId"].as_str().unwrap().to_owned()));
        }
        next = page["nextCursor"].as_str().map(str::to_owned);
        if next.is_none() {
            break;
        }
    }
    assert!(fresh_seen.contains(&created.session_id));
    let expired = app
        .oneshot(get(
            format!("{base}?archived=hide&limit=1&cursor=expired:1"),
            true,
        ))
        .await
        .unwrap();
    assert_eq!(expired.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn owner_creation_preparation_routes_require_bearer_authentication() {
    let root = tempfile::tempdir().unwrap();
    let identity = pharos_mesh::load_or_init_node_control(root.path(), "prepare-fixture").unwrap();
    let host_id = identity.device_id.clone();
    let node = pharos_http::build_node_state(NodeOptions {
        data_dir: root.path().to_path_buf(),
        identity,
        session_adapter: SessionAdapterChoice::None,
    }).unwrap();
    node.hosts.set_agent_override(&host_id, vec![]);
    let app = pharos_daemon::auth::with_node_owner_auth(
        pharos_http::node_router(node),
        pharos_daemon::AuthToken::new("fixture-owner").unwrap(),
    );
    let path = root.path().to_str().unwrap();
    let encoded_path: String = path.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    for (uri, expected) in [
        ("/api/v1/hosts/local/agents".to_string(), StatusCode::OK),
        (format!("/api/v1/hosts/local/fs?path={encoded_path}"), StatusCode::OK),
        (format!("/api/v1/hosts/local/worktrees?repoPath={encoded_path}"), StatusCode::BAD_REQUEST),
    ] {
        for auth in [None, Some("Bearer wrong-owner")] {
            let mut request = Request::builder().uri(&uri);
            if let Some(value) = auth { request = request.header("authorization", value); }
            let response = app.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
        }
        let response = app.clone().oneshot(Request::builder().uri(&uri)
            .header("authorization", "Bearer fixture-owner").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), expected, "{uri}");
    }
}
