//! Synthetic identities using the same private identity store as the server.
use better_auth::AuthConfig;
use better_auth::seaorm::sea_orm::DatabaseConnection;
use pharos_server::identity::{
    CheckedIdentity, IdentityAuth, IdentityStore, SignupPolicy, build_auth_with_policy,
};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use tokio::net::TcpListener;

pub struct Fixture {
    pub database: DatabaseConnection,
    pub store: CheckedIdentity,
    pub path: std::path::PathBuf,
    pub auth: IdentityAuth,
    pub listener: TcpListener,
    pub base: String,
    pub client: reqwest::Client,
    _directory: Option<tempfile::TempDir>,
}

pub async fn setup() -> Fixture {
    let root = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let mut fixture = setup_in(root.path()).await;
    fixture._directory = Some(root);
    fixture
}

pub async fn setup_in(root: &std::path::Path) -> Fixture {
    setup_in_with_port(root, 0).await
}

pub async fn setup_in_with_port(root: &std::path::Path, port: u16) -> Fixture {
    setup_in_with_port_and_origin(root, port, None).await
}

pub async fn setup_in_with_port_and_origin(
    root: &std::path::Path,
    port: u16,
    frontend_origin: Option<&str>,
) -> Fixture {
    use std::os::unix::fs::DirBuilderExt;
    let directory = root.join(format!("http-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .unwrap();
    let path = directory.join("identity.sqlite");
    let store = IdentityStore::initialize(&path).await.unwrap();
    let mut options = better_auth::seaorm::sea_orm::ConnectOptions::new(format!(
        "sqlite://{}?mode=rw",
        path.display()
    ));
    options.sqlx_logging(false);
    let database = better_auth::seaorm::sea_orm::Database::connect(options)
        .await
        .unwrap();
    let store = CheckedIdentity::from(store);
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut config = test_config(&base);
    if let Some(origin) = frontend_origin {
        config = config.trusted_origins(vec![origin.to_owned()]);
    }
    let auth = build_auth_with_policy(config, &store, SignupPolicy::BootstrapOnly)
        .await
        .unwrap();
    Fixture {
        _directory: None,
        database,
        store,
        path,
        auth,
        listener,
        base,
        client: reqwest::Client::new(),
    }
}

pub fn test_config(base: &str) -> AuthConfig {
    AuthConfig::new("0123456789abcdef0123456789abcdef")
        .base_url(base.to_owned())
        .base_path("/auth")
}

/// Call only after the test starts a listener with the auth router mounted at /auth.
pub async fn signup(client: &reqwest::Client, base: &str, email: &str) -> String {
    let response = client
        .post(format!("{base}/auth/sign-up/email"))
        .json(&json!({"email":email, "password":"LongSyntheticPassword123!", "name":"Person"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200, "signup failed");
    response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}
