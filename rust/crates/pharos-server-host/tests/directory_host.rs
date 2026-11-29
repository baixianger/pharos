//! Real identity and enrolled Node, exercising the assembled Host directory.
use axum::http::header;
use ed25519_dalek::{Signer, SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::{
    TenantId,
    bootstrap::{BootstrapOwner, initialize_new, open_ready},
};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

async fn capture(
    records: &mut Vec<serde_json::Value>,
    operation: &str,
    request: serde_json::Value,
    response: reqwest::Response,
    expected: u16,
) -> serde_json::Value {
    let status = response.status().as_u16();
    let cache = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body: serde_json::Value = response.json().await.expect("directory JSON response");
    assert_eq!(
        status, expected,
        "unexpected directory status for {operation}"
    );
    records.push(json!({"operationId":operation,"status":status,"cacheControl":cache,"request":request,"response":body}));
    records.last().unwrap()["response"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_host_directory_publish_read_remove_and_tenant_fence() {
    tokio::time::timeout(std::time::Duration::from_secs(30), directory_fixture())
        .await
        .expect("directory fixture timed out");
}
async fn directory_fixture() {
    let mut records = Vec::new();
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = dir.path().join("root");
    let web = dir.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture").unwrap();
    let origin = "https://fixture.test";
    let secret = "synthetic-only-secret-thirty-two-bytes";
    let config = pharos_server_host::HostConfig::new(origin).unwrap();
    let status = initialize_new(
        &root,
        pharos_server_host::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "owner@fixture.invalid",
            name: "Owner",
            password: "SyntheticPassword123!",
            organization_name: "Fixture",
            organization_slug: "fixture",
        },
    )
    .await
    .unwrap();
    let tenant = status.tenant_id.unwrap();
    let principal = status.owner_id.unwrap();
    let organization = status.organization_id.unwrap();
    let handles = open_ready(&root).await.unwrap();
    let tid = TenantId::parse(&tenant).unwrap();
    let membership = handles
        .tenants
        .membership_id(&principal, &tid)
        .await
        .unwrap();
    let (_, tenant_runtime) = handles.tenants.resolve(&principal, &tid).await.unwrap();
    let owner_actor = pharos_server::collaboration::ChatActor {
        kind: pharos_server::collaboration::ChatActorKind::User,
        actor_id: principal.clone(),
        owner_principal_id: principal.clone(),
        membership_instance: membership.clone(),
        session_ref: None,
    };
    let channel = tenant_runtime
        .collaboration()
        .unwrap()
        .create_channel(&owner_actor, "directory-shared", "Shared")
        .unwrap()
        .channel_id;
    let key = SigningKey::from_bytes(&[66; 32]);
    let challenge = handles
        .nodes
        .challenge(&tenant, &principal, origin)
        .unwrap();
    let proof = EnrollmentProof {
        version: 1,
        server_origin: origin.into(),
        tenant: tenant.clone(),
        principal: principal.clone(),
        challenge_id: challenge.id,
        nonce: challenge.nonce,
        expires_at: challenge.expires_at,
        local_node_id: "directory-test-node".into(),
        public_key: hex::encode(key.verifying_key().as_bytes()),
    };
    let signature = hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
    let (binding, token) = handles
        .nodes
        .enroll(&tenant, &principal, origin, &proof, &signature, &membership)
        .unwrap();
    drop(handles);
    let app = pharos_server_host::router(root.clone(), web, secret.into(), config)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let login = client
        .post(format!("{base}/auth/sign-in/email"))
        .header(header::HOST, "fixture.test")
        .header(header::ORIGIN, origin)
        .json(&json!({"email":"owner@fixture.invalid","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 200);
    let cookie = login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let path = format!("{base}/api/v1/tenants/{tenant}");
    let invite = client
        .post(format!("{path}/invitations"))
        .header(header::HOST, "fixture.test")
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({"email":"member@fixture.invalid","role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(invite.status(), 200);
    let invite: serde_json::Value = invite.json().await.unwrap();
    let invite_token = invite["acceptLink"]
        .as_str()
        .unwrap()
        .split("#token=")
        .nth(1)
        .unwrap();
    let accepted = client
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "fixture.test")
        .header(header::ORIGIN, origin)
        .json(&json!({"token":invite_token,"name":"Member","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), 200);
    let member_login = client
        .post(format!("{base}/auth/sign-in/email"))
        .header(header::HOST, "fixture.test")
        .header(header::ORIGIN, origin)
        .json(&json!({"email":"member@fixture.invalid","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(member_login.status(), 200);
    let member_cookie = member_login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let session = client
        .get(format!("{base}/auth/get-session"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &member_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(session.status(), 200);
    let session: serde_json::Value = session.json().await.unwrap();
    let member_id = session["user"]["id"].as_str().unwrap().to_owned();
    let presence = client
        .put(format!("{path}/nodes/me/presence"))
        .header(header::HOST, "fixture.test")
        .bearer_auth(&token)
        .json(&json!({"displayName":"Fixture device"}))
        .send()
        .await
        .unwrap();
    capture(
        &mut records,
        "publishServerNodePresence",
        json!({"displayName":"Fixture device"}),
        presence,
        200,
    )
    .await;
    let body = json!({"name":"Fixture session","providerType":null,"projectRef":null,"channelIds":[channel]});
    let missing = json!({"name":"Fixture session","projectRef":null,"channelIds":[channel]});
    let invalid = client
        .put(format!("{path}/nodes/me/sessions/session-ref"))
        .header(header::HOST, "fixture.test")
        .bearer_auth(&token)
        .json(&missing)
        .send()
        .await
        .unwrap();
    capture(
        &mut records,
        "publishServerDirectorySession",
        missing,
        invalid,
        400,
    )
    .await;
    let unknown = json!({"name":"Fixture session","providerType":null,"projectRef":null,"channelIds":[channel],"extra":"invalid"});
    let invalid = client
        .put(format!("{path}/nodes/me/sessions/session-ref"))
        .header(header::HOST, "fixture.test")
        .bearer_auth(&token)
        .json(&unknown)
        .send()
        .await
        .unwrap();
    capture(
        &mut records,
        "publishServerDirectorySession",
        unknown,
        invalid,
        400,
    )
    .await;
    let publish = client
        .put(format!("{path}/nodes/me/sessions/session-ref"))
        .header(header::HOST, "fixture.test")
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
        .unwrap();
    capture(
        &mut records,
        "publishServerDirectorySession",
        body.clone(),
        publish,
        200,
    )
    .await;
    let nodes = client
        .get(format!("{path}/nodes"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    let nodes = capture(
        &mut records,
        "listServerDirectoryNodes",
        serde_json::Value::Null,
        nodes,
        200,
    )
    .await;
    assert!(
        nodes["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["nodeId"] == binding.node_id)
    );
    let sessions = client
        .get(format!("{path}/sessions"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    let sessions = capture(
        &mut records,
        "listServerDirectorySessions",
        serde_json::Value::Null,
        sessions,
        200,
    )
    .await;
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 1);
    let hidden = client
        .get(format!("{path}/sessions"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &member_cookie)
        .send()
        .await
        .unwrap();
    let hidden = capture(
        &mut records,
        "listServerDirectorySessions",
        serde_json::Value::Null,
        hidden,
        200,
    )
    .await;
    assert!(hidden["sessions"].as_array().unwrap().is_empty());
    let authority = open_ready(&root).await.unwrap();
    let member_instance = authority
        .tenants
        .membership_id(&member_id, &tid)
        .await
        .unwrap();
    let member_actor = pharos_server::collaboration::ChatActor {
        kind: pharos_server::collaboration::ChatActorKind::User,
        actor_id: member_id.clone(),
        owner_principal_id: member_id.clone(),
        membership_instance: member_instance,
        session_ref: None,
    };
    tenant_runtime
        .collaboration()
        .unwrap()
        .set_member(&owner_actor, &channel, &member_actor, "member", true)
        .unwrap();
    drop(authority);
    let shared = client
        .get(format!("{path}/sessions"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &member_cookie)
        .send()
        .await
        .unwrap();
    let shared = capture(
        &mut records,
        "listServerDirectorySessions",
        serde_json::Value::Null,
        shared,
        200,
    )
    .await;
    assert_eq!(shared["sessions"].as_array().unwrap().len(), 1);
    let removed_member = client
        .post(format!("{base}/auth/organization/remove-member"))
        .header(header::HOST, "fixture.test")
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, &cookie)
        .json(&json!({"organizationId":organization,"memberIdOrEmail":"member@fixture.invalid"}))
        .send()
        .await
        .unwrap();
    assert_eq!(removed_member.status(), 200);
    let stale_member = client
        .get(format!("{path}/sessions"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &member_cookie)
        .send()
        .await
        .unwrap();
    capture(
        &mut records,
        "listServerDirectorySessions",
        serde_json::Value::Null,
        stale_member,
        403,
    )
    .await;
    let other = client
        .put(format!(
            "{base}/api/v1/tenants/other-tenant/nodes/me/presence"
        ))
        .header(header::HOST, "fixture.test")
        .bearer_auth(&token)
        .json(&json!({"displayName":"Fixture"}))
        .send()
        .await
        .unwrap();
    capture(
        &mut records,
        "publishServerNodePresence",
        json!({"displayName":"Fixture"}),
        other,
        403,
    )
    .await;
    let remove = client
        .delete(format!("{path}/nodes/me/sessions/session-ref"))
        .header(header::HOST, "fixture.test")
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    capture(
        &mut records,
        "removeServerDirectorySession",
        serde_json::Value::Null,
        remove,
        200,
    )
    .await;
    let sessions = client
        .get(format!("{path}/sessions"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    assert!(sessions["sessions"].as_array().unwrap().is_empty());
    if let Some(path) = std::env::var_os("PHAROS_DIRECTORY_RECEIPTS") {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let path = std::path::PathBuf::from(path);
        assert!(path.is_absolute());
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .unwrap();
        file.write_all(&serde_json::to_vec_pretty(&records).unwrap())
            .unwrap();
    }
    server.abort();
}
