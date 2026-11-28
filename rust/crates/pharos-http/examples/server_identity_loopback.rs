//! Synthetic loopback integration fixture, not a production Server.
#[path = "../../pharos-server/tests/support/identity.rs"]
mod identity_fixture;
use axum::{Router, http::StatusCode, routing::any};
use better_auth::integrations::axum::AxumIntegration;
use pharos_http::server_identity::{
    server_identity_router,
    tenant_bridge::{BetterAuthSessions, IdentityTenantBridge},
};
use pharos_http::tenant_projects::{tenant_bridge::ProjectTenantBridge, tenant_projects_router};
use pharos_server::nodes::NodeStore;
use pharos_server::{TenantCatalog, identity::IdentityMembership, tenant_access::TenantAccess};
use pharos_server_http::nodes::nodes_router;
use serde_json::json;
use std::{path::PathBuf, sync::Arc};
use tower_http::services::{ServeDir, ServeFile};

#[tokio::main]
async fn main() {
    use std::os::unix::fs::DirBuilderExt;
    let mut args = std::env::args().skip(1);
    let root =
        PathBuf::from(args.next().expect(
            "usage: server_identity_loopback NEW_ROOT PORT FRONTEND_ORIGIN [WEB_DIST_ROOT]",
        ));
    let port: u16 = args
        .next()
        .expect("missing port")
        .parse()
        .expect("invalid port");
    let frontend_origin = args.next().expect("missing frontend origin");
    let web_dist = args.next().map(PathBuf::from);
    let frontend = reqwest::Url::parse(&frontend_origin).expect("invalid frontend origin");
    assert!(
        root.is_absolute()
            && port != 0
            && args.next().is_none()
            && frontend.scheme() == "http"
            && frontend.host_str() == Some("127.0.0.1")
            && frontend.port().is_some()
            && frontend.path() == "/"
            && frontend.query().is_none()
            && frontend.fragment().is_none()
            && frontend_origin == frontend.origin().ascii_serialization(),
        "absolute NEW_ROOT, nonzero PORT and exact loopback FRONTEND_ORIGIN required"
    );
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .expect("NEW_ROOT must not exist");
    let static_root = if let Some(source) = web_dist {
        assert!(
            source.is_absolute() && source.is_dir() && source.join("index.html").is_file(),
            "WEB_DIST_ROOT must be an absolute directory with index.html"
        );
        let target = root.join("static");
        copy_static(&source, &target).expect("copy static build");
        Some(target)
    } else {
        None
    };
    let fixture =
        identity_fixture::setup_in_with_port_and_origin(&root, port, Some(&frontend_origin)).await;
    let catalog = TenantCatalog::initialize(root.join("catalog")).unwrap();
    let access = TenantAccess::initialize(
        catalog,
        root.join("mapping.sqlite"),
        IdentityMembership::new(&fixture.store),
    )
    .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: BetterAuthSessions(fixture.auth.clone()),
        tenants: access,
    });
    let nodes = NodeStore::initialize(root.join("nodes.sqlite")).expect("fresh node store");
    let mut app = Router::new()
        .nest("/auth", fixture.auth.clone().axum_router())
        .with_state(fixture.auth)
        .merge(server_identity_router(bridge.clone()))
        .merge(tenant_projects_router(
            Arc::new(ProjectTenantBridge(bridge.clone())),
            [frontend_origin.clone(), fixture.base.clone()]
                .into_iter()
                .collect(),
        ))
        .merge(nodes_router(
            bridge.clone(),
            nodes,
            fixture.base.clone(),
            [frontend_origin.clone(), fixture.base.clone()]
                .into_iter()
                .collect(),
        ));
    if let Some(web) = static_root {
        app = app
            .route("/api", any(|| async { StatusCode::NOT_FOUND }))
            .route("/api/{*path}", any(|| async { StatusCode::NOT_FOUND }))
            .fallback_service(ServeDir::new(&web).fallback(ServeFile::new(web.join("index.html"))));
    }
    let server = tokio::spawn(async move { axum::serve(fixture.listener, app).await.unwrap() });
    let alice =
        identity_fixture::signup(&fixture.client, &fixture.base, "alice@example.test").await;
    let bob = identity_fixture::signup(&fixture.client, &fixture.base, "bob@example.test").await;
    for (cookie, slug) in [(&alice, "org-a"), (&alice, "org-a-second"), (&bob, "org-b")] {
        let response = fixture
            .client
            .post(format!("{}/auth/organization/create", fixture.base))
            .header("cookie", cookie)
            .header("origin", &fixture.base)
            .json(&json!({"name":slug,"slug":slug}))
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            200,
            "synthetic organization creation failed"
        );
        let org = response.json::<serde_json::Value>().await.unwrap();
        bridge
            .tenants
            .provision(org["id"].as_str().expect("organization id"))
            .unwrap();
    }
    println!(
        "Synthetic fixture ready at {} (test-only SQLite in {})",
        fixture.base,
        root.display()
    );
    server.await.unwrap();
}

/// Copy a frozen Web build into this fixture's private root, rejecting symlinks.
fn copy_static(source: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    std::fs::DirBuilder::new().mode(0o700).create(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let destination = target.join(entry.file_name());
        if kind.is_dir() {
            copy_static(&entry.path(), &destination)?;
        } else if kind.is_file() {
            let mut input = std::fs::File::open(entry.path())?;
            let mut output = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(destination)?;
            std::io::copy(&mut input, &mut output)?;
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "unsupported static entry",
            ));
        }
    }
    Ok(())
}
