//! Synthetic owner HTTP tests; no production credentials or remote service.
use super::*;
use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use std::{
    os::unix::fs::PermissionsExt,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tower::ServiceExt;

#[test]
fn standard_service_device_path_uses_node_home_and_xdg() {
    let data = std::path::Path::new("/fixture/runtime");
    assert_eq!(device_path_for(data, None, Some("/fixture".into()), None), PathBuf::from("/fixture/config/pharos/node/device.json"));
    assert_eq!(device_path_for(data, None, None, Some("/fixture/config".into())), PathBuf::from("/fixture/config/pharos/node/device.json"));
    assert_eq!(device_path_for(data, Some("/fixture/custom".into()), Some("/fixture".into()), None), PathBuf::from("/fixture/custom"));
}

#[tokio::test]
async fn owner_machine_resolution_requires_binding_origin_and_live_node() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let identity = pharos_mesh::load_or_init_node_control(tmp.path(), "Synthetic").unwrap();
    let key = pharos_mesh::load_signing_key(tmp.path()).unwrap();
    let node_id = format!(
        "ed25519:{}",
        key.verifying_key()
            .as_bytes()
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>()
    );
    let local_id = identity.device_id.clone();
    let mode = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let stub_mode = mode.clone();
    let stub_entered = entered.clone();
    let stub_release = release.clone();
    let stub_node = node_id.clone();
    let stub_local = local_id.clone();
    let remote = Router::new().route("/api/v1/tenants/tenant/nodes/me", axum::routing::get(move |headers: axum::http::HeaderMap| {
        let mode = stub_mode.clone(); let entered = stub_entered.clone(); let release = stub_release.clone();
        let node = stub_node.clone(); let local = stub_local.clone();
        async move {
            if headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) != Some("Bearer synthetic-node") { return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({}))); }
            let current = mode.load(Ordering::SeqCst);
            if current == 2 { entered.notify_one(); release.notified().await; }
            if current == 1 { return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({}))); }
            if current == 5 { return (StatusCode::FOUND, Json(serde_json::json!({}))); }
            (StatusCode::OK, Json(serde_json::json!({"status":"active","nodeId":if current == 3 {"wrong"} else {&node},"localNodeId":if current == 4 {"wrong-local"} else {&local}})))
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server_origin = format!("http://{}", listener.local_addr().unwrap());
    let remote_task = tokio::spawn(async move { axum::serve(listener, remote).await.unwrap() });
    let device_path = tmp.path().join("device.json");
    let device = serde_json::json!({"bindingVersion":1,"base":format!("{server_origin}/"),"origin":server_origin,"tenant":"tenant","nodeId":node_id,"localNodeId":local_id,"credential":"synthetic-node"});
    std::fs::create_dir(tmp.path().join("state")).unwrap();
    let node = pharos_http::build_node_state(pharos_http::NodeOptions {
        data_dir: tmp.path().join("state"),
        identity: identity.clone(),
        session_adapter: pharos_http::SessionAdapterChoice::None,
    })
    .unwrap();
    // The same composition as the daemon: device present, no grant directory or Sessions.
    let composed = |origin| {
        compose_hosted_directory(
            pharos_http::node_router(node.clone()),
            node.clone(),
            tmp.path(),
            &identity,
            None,
            None,
            None,
            Some(device_path.clone().into_os_string()),
            origin,
        )
        .unwrap()
    };
    let unconfigured = with_node_owner_directory_auth(
        composed(None),
        crate::AuthToken::new("owner-secret").unwrap(),
    );
    let app = with_node_browser_directory_auth(
        composed(Some("https://app.example".to_owned())),
        crate::AuthToken::new("owner-secret").unwrap(),
        node.clone(),
        "https://app.example",
    )
    .unwrap();
    let body = serde_json::json!({"serverOrigin":server_origin,"tenantId":"tenant","serverNodeId":node_id}).to_string();
    let request = |bearer: Option<&str>, origin: Option<&str>, body: String| {
        let mut r = Request::post("/api/v1/node/directory/resolve-node")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(v) = bearer {
            r = r.header(header::AUTHORIZATION, v);
        }
        if let Some(v) = origin {
            r = r.header(header::ORIGIN, v);
        }
        r.body(Body::from(body)).unwrap()
    };
    let mut records = Vec::new();
    macro_rules! check_error {
        ($response:expr, $expected:expr) => {{
            let response = $response;
            assert_eq!(response.status(), $expected);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let code = match $expected { StatusCode::UNAUTHORIZED => "unauthorized", StatusCode::FORBIDDEN => "forbidden", StatusCode::BAD_REQUEST => "invalidRequest", StatusCode::SERVICE_UNAVAILABLE => "unavailable", _ => panic!("unexpected error") };
            assert_eq!(value["error"]["code"], code);
            records.push(serde_json::json!({"operationId":"resolveNodeDirectoryNode","status":$expected.as_u16(),"cacheControl":"no-store","request":null,"response":value}));
        }}
    }
    // A standard composition with no explicit device path still mounts the
    // route, and owner authentication is enforced before looking up identity.
    let standard = with_node_owner_directory_auth(
        compose_hosted_directory(pharos_http::node_router(node.clone()), node.clone(), tmp.path(), &identity,
            None, None, None, None, None).unwrap(),
        crate::AuthToken::new("owner-secret").unwrap(),
    );
    assert_eq!(standard.oneshot(request(None, None, body.clone())).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    // The same daemon/router starts unpaired and observes enrollment later.
    check_error!(app.clone().oneshot(request(Some("Bearer owner-secret"), Some("https://app.example"), body.clone())).await.unwrap(), StatusCode::FORBIDDEN);
    std::fs::write(&device_path, device.to_string()).unwrap();
    std::fs::set_permissions(&device_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let response = unconfigured.clone()
        .oneshot(request(
            Some("Bearer owner-secret"),
            Some("https://app.example"),
            body.clone(),
        ))
        .await
        .unwrap();
    check_error!(response, StatusCode::FORBIDDEN);
    let response = unconfigured.clone()
        .oneshot(request(Some("Bearer owner-secret"), None, body.clone()))
        .await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(), serde_json::json!({"localNodeId":local_id}));
    for (bearer, origin, expected) in [
        (None, None, StatusCode::UNAUTHORIZED),
        (Some("Bearer wrong"), None, StatusCode::UNAUTHORIZED),
        (Some("Bearer owner-secret"), Some("https://evil.example"), StatusCode::FORBIDDEN),
        (Some("Bearer owner-secret"), Some("null"), StatusCode::FORBIDDEN),
    ] {
        check_error!(unconfigured.clone().oneshot(request(bearer, origin, body.clone())).await.unwrap(), expected);
    }
    for (bearer, origin, expected) in [
        (None, Some("https://app.example"), 401),
        (Some("Bearer wrong"), Some("https://app.example"), 401),
        (Some("Bearer owner-secret"), None, 403),
        (
            Some("Bearer owner-secret"),
            Some("https://evil.example"),
            403,
        ),
    ] {
        let response = app
            .clone()
            .oneshot(request(bearer, origin, body.clone()))
            .await
            .unwrap();
        check_error!(response, StatusCode::from_u16(expected).unwrap());
    }
    let duplicate_origin = Request::post("/api/v1/node/directory/resolve-node")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, "Bearer owner-secret")
        .header(header::ORIGIN, "https://app.example")
        .header(header::ORIGIN, "https://app.example")
        .body(Body::from(body.clone()))
        .unwrap();
    check_error!(
        app.clone().oneshot(duplicate_origin).await.unwrap(),
        StatusCode::FORBIDDEN
    );
    let duplicate_bearer = Request::post("/api/v1/node/directory/resolve-node")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, "Bearer owner-secret")
        .header(header::AUTHORIZATION, "Bearer owner-secret")
        .header(header::ORIGIN, "https://app.example")
        .body(Body::from(body.clone()))
        .unwrap();
    check_error!(
        app.clone().oneshot(duplicate_bearer).await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    let preflight = Request::builder()
        .method("OPTIONS")
        .uri("/api/v1/node/directory/resolve-node")
        .header(header::ORIGIN, "https://app.example")
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(preflight).await.unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "https://app.example"
    );
    let bad_preflight = Request::builder()
        .method("OPTIONS")
        .uri("/api/v1/node/directory/resolve-node")
        .header(header::ORIGIN, "https://evil.example")
        .body(Body::empty())
        .unwrap();
    check_error!(
        app.clone().oneshot(bad_preflight).await.unwrap(),
        StatusCode::UNAUTHORIZED
    );
    let response = app
        .clone()
        .oneshot(request(
            Some("Bearer owner-secret"),
            Some("https://app.example"),
            body.clone(),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let successful: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(successful, serde_json::json!({"localNodeId":local_id}));
    records.push(serde_json::json!({"operationId":"resolveNodeDirectoryNode","status":200,"cacheControl":"no-store","request":serde_json::from_str::<serde_json::Value>(&body).unwrap(),"response":successful}));
    std::fs::remove_file(&device_path).unwrap();
    check_error!(app.clone().oneshot(request(Some("Bearer owner-secret"), Some("https://app.example"), body.clone())).await.unwrap(), StatusCode::FORBIDDEN);
    std::fs::write(&device_path, device.to_string()).unwrap();
    std::fs::set_permissions(&device_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let no_owner = Request::get(format!("/api/v1/machines/{local_id}/usage"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(no_owner).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let invalid = body.replace("\"tenant\"", "\"foreign\"");
    check_error!(
        app.clone()
            .oneshot(request(
                Some("Bearer owner-secret"),
                Some("https://app.example"),
                invalid
            ))
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    check_error!(
        app.clone()
            .oneshot(request(
                Some("Bearer owner-secret"),
                Some("https://app.example"),
                "{}".into()
            ))
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    let mut extra: serde_json::Value = serde_json::from_str(&body).unwrap();
    extra["sessionRef"] = serde_json::json!("not-permitted");
    check_error!(
        app.clone()
            .oneshot(request(
                Some("Bearer owner-secret"),
                Some("https://app.example"),
                extra.to_string()
            ))
            .await
            .unwrap(),
        StatusCode::BAD_REQUEST
    );
    let signing_path = tmp.path().join("signing.key");
    let signing = std::fs::read(&signing_path).unwrap();
    std::fs::write(&signing_path, b"changed").unwrap();
    check_error!(
        app.clone()
            .oneshot(request(
                Some("Bearer owner-secret"),
                Some("https://app.example"),
                body.clone()
            ))
            .await
            .unwrap(),
        StatusCode::FORBIDDEN
    );
    std::fs::write(&signing_path, signing).unwrap();
    let symlink_path = tmp.path().join("symlink-device");
    std::os::unix::fs::symlink(&device_path, &symlink_path).unwrap();
    assert!(
        pharos_http::node_directory_mapping::load_enrollment(symlink_path, &local_id, &node_id)
            .is_err()
    );
    for m in [1, 3, 4] {
        mode.store(m, Ordering::SeqCst);
        check_error!(
            app.clone()
                .oneshot(request(
                    Some("Bearer owner-secret"),
                    Some("https://app.example"),
                    body.clone()
                ))
                .await
                .unwrap(),
            StatusCode::FORBIDDEN
        );
    }
    mode.store(5, Ordering::SeqCst);
    check_error!(
        app.clone()
            .oneshot(request(
                Some("Bearer owner-secret"),
                Some("https://app.example"),
                body.clone()
            ))
            .await
            .unwrap(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    mode.store(2, Ordering::SeqCst);
    let pending = tokio::spawn(app.clone().oneshot(request(
        Some("Bearer owner-secret"),
        Some("https://app.example"),
        body.clone(),
    )));
    tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    std::fs::write(&device_path, "changed").unwrap();
    release.notify_one();
    check_error!(pending.await.unwrap().unwrap(), StatusCode::FORBIDDEN);
    std::fs::write(&device_path, device.to_string()).unwrap();
    remote_task.abort();
    let _ = remote_task.await;
    check_error!(
        app.oneshot(request(
            Some("Bearer owner-secret"),
            Some("https://app.example"),
            body
        ))
        .await
        .unwrap(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    if let Some(output) = std::env::var_os("PHAROS_MACHINE_COMPONENT_RECEIPTS") {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let path = std::path::PathBuf::from(output);
        assert!(path.is_absolute());
        let parent = path.parent().unwrap().metadata().unwrap();
        assert!(parent.is_dir() && parent.permissions().mode() & 0o077 == 0);
        #[cfg(target_os = "macos")]
        const NOFOLLOW: i32 = 0x100 | 0x4;
        #[cfg(target_os = "linux")]
        const NOFOLLOW: i32 = 0x20000 | 0x800;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(NOFOLLOW)
            .open(path)
            .unwrap();
        file.write_all(&serde_json::to_vec_pretty(&records).unwrap())
            .unwrap();
    }
}
