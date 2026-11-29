#![cfg(feature = "identity")]
use better_auth::AuthConfig;
use better_auth::integrations::axum::AxumIntegration;
use pharos_server::bootstrap::{self, BootstrapError, BootstrapOwner};
use pharos_server::identity::build_auth;

fn config() -> AuthConfig {
    AuthConfig::new("0123456789abcdef0123456789abcdef")
        .base_url("http://127.0.0.1:31998".to_owned())
        .base_path("/auth")
}
fn owner() -> BootstrapOwner<'static> {
    BootstrapOwner {
        email: "owner@example.test",
        name: "Synthetic Owner",
        password: "LongSyntheticPassword123!",
        organization_name: "Synthetic Org",
        organization_slug: "synthetic-org",
    }
}
#[tokio::test]
async fn fresh_bootstrap_reopens_and_public_signup_is_closed() {
    let parent = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../internal/evidence/2026-11-22-identity-runtime");
    use std::os::unix::fs::DirBuilderExt;
    let parent = parent.join(format!("bootstrap-fixture-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&parent)
        .unwrap();
    let root = parent.join("instance");
    let result = bootstrap::initialize_new(&root, config(), owner())
        .await
        .unwrap();
    assert_eq!(result.phase, "ready");
    assert!(
        !std::fs::read_to_string(root.join("bootstrap.json"))
            .unwrap()
            .contains("LongSyntheticPassword")
    );
    assert_eq!(
        bootstrap::initialize_new(&root, config(), owner())
            .await
            .unwrap_err(),
        BootstrapError::ExistingRoot
    );
    let handles = bootstrap::open_ready(&root).await.unwrap();
    let auth = build_auth(config(), &handles.identity).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = axum::Router::new()
        .nest("/auth", auth.clone().axum_router())
        .with_state(auth);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let response = reqwest::Client::new().post(format!("http://{addr}/auth/sign-up/email"))
        .json(&serde_json::json!({"email":"second@example.test","name":"Second","password":"LongSyntheticPassword123!"})).send().await.unwrap();
    assert!(
        response.status().is_client_error(),
        "signup must be disabled: {}",
        response.status()
    );
    server.abort();
    drop(handles);
    std::fs::rename(
        root.join("nodes.sqlite"),
        root.join("nodes.sqlite.quarantine"),
    )
    .unwrap();
    assert!(
        bootstrap::open_ready(&root).await.is_err(),
        "missing node registry must fail closed"
    );
}
#[tokio::test]
async fn incomplete_root_is_never_adopted() {
    let parent = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../internal/evidence/2026-11-22-identity-runtime");
    use std::os::unix::fs::DirBuilderExt;
    let parent = parent.join(format!("bootstrap-fixture-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&parent)
        .unwrap();
    let root = parent.join("instance");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    assert!(bootstrap::open_ready(&root).await.is_err());
    assert_eq!(
        bootstrap::initialize_new(&root, config(), owner())
            .await
            .unwrap_err(),
        BootstrapError::ExistingRoot
    );
}
