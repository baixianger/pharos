#![cfg(feature = "server-identity")]
//! Synthetic loopback integration; never uses a machine's actual identity or credentials.
#[path = "../../pharos-server/tests/support/identity.rs"]
mod identity_fixture;
use axum::Router;
use better_auth::integrations::axum::AxumIntegration;
use pharos_http::server_identity::{
    server_identity_router,
    tenant_bridge::{BetterAuthSessions, IdentityTenantBridge},
};
use pharos_server::{
    TenantCatalog, identity::IdentityMembership, nodes::NodeStore, tenant_access::TenantAccess,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    process::{Command, Stdio},
    sync::Arc,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_device_login_and_node_enrollment_use_real_adapters() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../internal/evidence/2026-11-22-identity-runtime")
        .join(format!("cli-node-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let fixture = identity_fixture::setup_in(&root).await;
    let base = fixture.base.clone();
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
    let nodes = NodeStore::initialize(root.join("nodes.sqlite")).unwrap();
    let app = Router::new()
        .nest("/auth", fixture.auth.clone().axum_router())
        .with_state(fixture.auth.clone())
        .merge(server_identity_router(bridge.clone()))
        .merge(pharos_server_http::nodes::nodes_router(
            bridge.clone(),
            nodes,
            base.clone(),
            [base.clone()].into_iter().collect(),
        ));
    let server = tokio::spawn(async move { axum::serve(fixture.listener, app).await.unwrap() });
    let cookie = identity_fixture::signup(&fixture.client, &base, "cli-node@example.test").await;
    let response = fixture
        .client
        .post(format!("{base}/auth/organization/create"))
        .header("origin", &base)
        .header("cookie", &cookie)
        .json(&json!({"name":"Test","slug":"test"}))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());
    let org: Value = response.json().await.unwrap();
    let tenant = bridge
        .tenants
        .provision(org["id"].as_str().unwrap())
        .unwrap()
        .as_str()
        .to_owned();
    let cli = std::env::var("PHAROS_CLI_TEST_BIN")
        .expect("PHAROS_CLI_TEST_BIN points at freshly built client-only binary");
    let session = root.join("user-session");
    let dev = root.join("device-session");
    let node = root.join("node");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&node)
        .unwrap();
    // RFC 8032 public test vector; not a real machine key.
    let hexkey = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
    let secret: Vec<u8> = hexkey
        .as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
        .collect();
    std::fs::write(node.join("signing.key"), secret).unwrap();
    std::fs::set_permissions(
        node.join("signing.key"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    std::fs::write(node.join("node-identity.json"),json!({"deviceId":"synthetic-local-node","signingPublicKeyB64":"11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="}).to_string()).unwrap();
    let session_str = session.to_str().unwrap();
    let node_str = node.to_str().unwrap();
    let dev_str = dev.to_str().unwrap();
    let common = [
        "--base-url",
        base.as_str(),
        "--origin",
        base.as_str(),
        "--cookie-file",
        session_str,
    ];
    let mut login = Command::new(&cli)
        .args(["identity", "login"])
        .args(common)
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(login.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let code = line.trim().split_whitespace().last().expect("user code");
    let claim = fixture
        .client
        .get(format!("{base}/auth/device"))
        .query(&[("user_code", code)])
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert!(claim.status().is_success());
    let approval = fixture
        .client
        .post(format!("{base}/auth/device/approve"))
        .header("origin", &base)
        .header("cookie", &cookie)
        .json(&json!({"userCode":code}))
        .send()
        .await
        .unwrap();
    assert!(approval.status().is_success());
    let output = login.wait_with_output().unwrap();
    assert!(output.status.success(), "device login failed");
    let command = |args: Vec<&str>| {
        let output = Command::new(&cli).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "CLI failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let status = command([vec!["identity", "status"], common.to_vec()].concat());
    assert!(
        status["tenants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["tenantId"] == tenant)
    );
    let enroll = || {
        command(
            [
                vec!["node", "enroll"],
                common.to_vec(),
                vec![
                    "--tenant",
                    &tenant,
                    "--node-dir",
                    node_str,
                    "--device-file",
                    dev_str,
                ],
            ]
            .concat(),
        )
    };
    let created = enroll();
    let id = created["nodeId"].as_str().unwrap().to_owned();
    command(vec![
        "node",
        "status",
        "--base-url",
        &base,
        "--origin",
        &base,
        "--tenant",
        &tenant,
        "--device-file",
        dev_str,
    ]);
    command(
        [
            vec!["node", "revoke"],
            common.to_vec(),
            vec!["--tenant", &tenant, "--device-file", dev_str],
        ]
        .concat(),
    );
    enroll();
    command(
        [
            vec!["node", "revoke"],
            common.to_vec(),
            vec!["--tenant", &tenant, "--node-id", &id],
        ]
        .concat(),
    );
    let revoked = Command::new(&cli)
        .args([
            "node",
            "status",
            "--base-url",
            &base,
            "--origin",
            &base,
            "--tenant",
            &tenant,
            "--device-file",
            dev_str,
        ])
        .output()
        .unwrap();
    assert!(!revoked.status.success());
    command([vec!["identity", "logout"], common.to_vec()].concat());
    assert!(!session.exists());
    let logged_out = Command::new(&cli)
        .args([vec!["identity", "status"], common.to_vec()].concat())
        .output()
        .unwrap();
    assert!(!logged_out.status.success());
    server.abort();
}
