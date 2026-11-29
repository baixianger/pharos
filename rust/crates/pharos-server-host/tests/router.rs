//! Fresh synthetic stores only; no listener or user data.
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use pharos_server::bootstrap::{BootstrapOwner, initialize_new};
use tower::ServiceExt;

#[tokio::test]
async fn host_routes_and_registration_policy_fail_closed() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = temp.path().join("root");
    let config = pharos_server_host::HostConfig::new("https://pharos.constpi.com").unwrap();
    let auth_config =
        pharos_server_host::auth_config("synthetic-test-secret-32-bytes-long".into(), &config);
    initialize_new(
        &root,
        auth_config,
        BootstrapOwner {
            email: "person@example.test",
            name: "Person",
            password: "SyntheticPassword123!",
            organization_name: "Example",
            organization_slug: "example",
        },
    )
    .await
    .unwrap();
    let web = root.join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture-index").unwrap();
    let app = pharos_server_host::router(
        root.to_path_buf(),
        web,
        "synthetic-test-secret-32-bytes-long".into(),
        config,
    )
    .await
    .unwrap();
    async fn call(
        app: axum::Router,
        host: &str,
        method: &str,
        path: &str,
        body: &str,
    ) -> (StatusCode, String) {
        let response = app
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header(header::HOST, host)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_owned()))
                    .unwrap(),
            )
            .await
            .unwrap();
        (
            response.status(),
            String::from_utf8(to_bytes(response.into_body(), 4096).await.unwrap().to_vec())
                .unwrap(),
        )
    }
    assert_eq!(
        call(app.clone(), "attacker.example", "GET", "/health", "")
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(app.clone(), "pharos.constpi.com", "GET", "/health", "").await,
        (StatusCode::OK, "ok".into())
    );
    for path in ["/workspace", "/device"] {
        let result = call(app.clone(), "pharos.constpi.com", "GET", path, "").await;
        assert_eq!(result, (StatusCode::OK, "fixture-index".into()));
    }
    let auth_unknown = call(
        app.clone(),
        "pharos.constpi.com",
        "GET",
        "/auth/not-a-route",
        "",
    )
    .await;
    assert_eq!(auth_unknown.0, StatusCode::NOT_FOUND);
    assert!(!auth_unknown.1.contains("fixture-index"));
    let unknown = call(
        app.clone(),
        "pharos.constpi.com",
        "GET",
        "/api/not-a-route",
        "",
    )
    .await;
    assert_eq!(unknown.0, StatusCode::NOT_FOUND);
    assert!(!unknown.1.contains("fixture-index"));
    assert_eq!(
        call(app.clone(), "pharos.constpi.com", "GET", "/ready", "")
            .await
            .0,
        StatusCode::OK
    );
    let mapping = root.join("mapping.sqlite");
    let displaced = root.join("mapping-unavailable.sqlite");
    std::fs::rename(&mapping, &displaced).unwrap();
    let readiness = call(app.clone(), "pharos.constpi.com", "GET", "/ready", "")
        .await
        .0;
    std::fs::rename(&displaced, &mapping).unwrap();
    assert_eq!(readiness, StatusCode::SERVICE_UNAVAILABLE);
    assert!(pharos_server_host::HostConfig::new("http://pharos.constpi.com").is_err());
    assert!(pharos_server_host::HostConfig::new("https://pharos.constpi.com/path").is_err());
    assert!(pharos_server_host::HostConfig::new("https://user@pharos.constpi.com").is_err());
    let signup = call(
        app,
        "pharos.constpi.com",
        "POST",
        "/auth/sign-up/email",
        r#"{"email":"person@example.test","password":"SyntheticPassword123!","name":"Person"}"#,
    )
    .await;
    assert!(!signup.0.is_success(), "public signup must be disabled");
}
