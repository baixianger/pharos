//! Real BetterAuth Host and enrolled Node fixture; all stores are synthetic.
use axum::http::header;
use ed25519_dalek::{Signer, SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::{
    TenantId,
    bootstrap::{BootstrapOwner, initialize_new, open_ready},
    collaboration::{ChatActor, ChatActorKind},
    tenant_directory::{Directory, PublishedSession},
};
use serde_json::json;
use std::{
    os::unix::fs::PermissionsExt,
    sync::atomic::Ordering,
    time::{SystemTime, UNIX_EPOCH},
};

const ORIGIN: &str = "https://fixture.test";
const SECRET: &str = "synthetic-only-secret-thirty-two-bytes";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_host_real_identity_enrollment_and_shutdown() {
    native_host_roundtrip(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_host_durable_only_v2_roundtrip() {
    native_host_roundtrip(false).await;
}

async fn native_host_roundtrip(ephemeral_enabled: bool) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = tmp.path().join("root");
    let web = tmp.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture SPA").unwrap();
    let off = pharos_server_host::HostConfig::new(ORIGIN).unwrap();
    let status = initialize_new(
        &root,
        pharos_server_host::auth_config(SECRET.into(), &off),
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
    let owner = status.owner_id.unwrap();
    let organization = status.organization_id.unwrap();
    let handles = open_ready(&root).await.unwrap();
    let tid = TenantId::parse(&tenant).unwrap();
    let (_, runtime) = handles.tenants.resolve(&owner, &tid).await.unwrap();
    runtime.native_human_queue().unwrap();
    let membership = handles.tenants.membership_id(&owner, &tid).await.unwrap();
    let actor = ChatActor {
        kind: ChatActorKind::User,
        actor_id: owner.clone(),
        owner_principal_id: owner.clone(),
        membership_instance: membership.clone(),
        session_ref: None,
    };
    let channel = runtime
        .collaboration()
        .unwrap()
        .create_channel(&actor, "native-host-fixture", "Fixture")
        .unwrap()
        .channel_id;
    let key = SigningKey::from_bytes(&[41; 32]);
    let challenge = handles.nodes.challenge(&tenant, &owner, ORIGIN).unwrap();
    let proof = EnrollmentProof {
        version: 1,
        server_origin: ORIGIN.into(),
        tenant: tenant.clone(),
        principal: owner.clone(),
        challenge_id: challenge.id,
        nonce: challenge.nonce,
        expires_at: challenge.expires_at,
        local_node_id: "native-test-node".into(),
        public_key: hex::encode(key.verifying_key().as_bytes()),
    };
    let signature = hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
    let (binding, token) = handles
        .nodes
        .enroll(&tenant, &owner, ORIGIN, &proof, &signature, &membership)
        .unwrap();
    Directory::open(&runtime)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: binding.node_id.clone(),
            session_ref: "shared".into(),
            owner: owner.clone(),
            membership: membership.clone(),
            name: "fixture".into(),
            provider: None,
            project: None,
            channels: vec![channel.clone()],
        })
        .unwrap();
    drop(handles);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut invalid = pharos_server_host::HostConfig::new(ORIGIN).unwrap();
    invalid.native_human_ephemeral_enabled = true;
    assert!(pharos_server_host::router(root.clone(), web.clone(), SECRET.into(), invalid).await.is_err());
    let app = pharos_server_host::router(root.clone(), web.clone(), SECRET.into(), off)
        .await
        .unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::new();
    let path = format!("{base}/api/v1/tenants/{tenant}");
    let disabled = client
        .get(format!("{path}/human-board/native?channelId={channel}"))
        .header(header::HOST, "fixture.test")
        .send()
        .await
        .unwrap();
    assert_eq!(disabled.status(), 404);
    task.abort();
    let _ = task.await;
    let mut on = pharos_server_host::HostConfig::new(ORIGIN).unwrap();
    on.native_human_enabled = true;
    on.native_human_ephemeral_enabled = ephemeral_enabled;
    let stop = on.native_human_stop.clone();
    let jobs = on.native_human_tasks.clone();
    let lifecycle = pharos_server_host::host_lifecycle::HostLifecycle::from_config(&on);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = pharos_server_host::router(root.clone(), web.clone(), SECRET.into(), on)
        .await
        .unwrap();
    let mut competing = pharos_server_host::HostConfig::new(ORIGIN).unwrap();
    competing.native_human_enabled = true;
    competing.native_human_ephemeral_enabled = true;
    assert!(pharos_server_host::router(root.clone(), web.clone(), SECRET.into(), competing).await.is_err());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    assert!(pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root).is_err());
    let login = client
        .post(format!("{base}/auth/sign-in/email"))
        .header(header::HOST, "fixture.test")
        .header(header::ORIGIN, ORIGIN)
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
        .header(header::COOKIE, &cookie)
        .header(header::ORIGIN, ORIGIN)
        .json(&json!({"email":"outside@fixture.invalid","role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(invite.status(), 200);
    let invite: serde_json::Value = invite.json().await.unwrap();
    let invitation_token = invite["acceptLink"]
        .as_str()
        .unwrap()
        .split("#token=")
        .nth(1)
        .unwrap();
    let accepted = client
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "fixture.test")
        .header(header::ORIGIN, ORIGIN)
        .json(
            &json!({"token":invitation_token,"name":"Outside","password":"SyntheticPassword123!"}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), 200);
    let outsider = client
        .post(format!("{base}/auth/sign-in/email"))
        .header(header::HOST, "fixture.test")
        .header(header::ORIGIN, ORIGIN)
        .json(&json!({"email":"outside@fixture.invalid","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(outsider.status(), 200);
    let outsider_cookie = outsider.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let verify = open_ready(&root).await.unwrap();
    assert_eq!(
        verify.tenants.membership_id(&owner, &tid).await.unwrap(),
        membership
    );
    let active = verify
        .nodes
        .active_binding(&tenant, &binding.node_id)
        .unwrap();
    assert_eq!(
        (&active.principal, &active.membership_id),
        (&owner, &membership)
    );
    let (_, verify_runtime) = verify.tenants.resolve(&owner, &tid).await.unwrap();
    assert!(
        verify_runtime
            .collaboration()
            .unwrap()
            .members(&actor, &channel)
            .is_ok()
    );
    assert!(
        Directory::open(&verify_runtime)
            .unwrap()
            .sessions()
            .unwrap()
            .iter()
            .any(|s| s.node_id == binding.node_id
                && s.session_ref == "shared"
                && s.owner == owner
                && s.membership == membership
                && s.channels.contains(&channel))
    );
    let verify_auth = pharos_server::identity::build_auth(
        pharos_server_host::auth_config(
            SECRET.into(),
            &pharos_server_host::HostConfig::new(ORIGIN).unwrap(),
        ),
        &verify.identity,
    )
    .await
    .unwrap();
    let live = pharos_server_http::agents::LiveAuthority {
        bridge: std::sync::Arc::new(
            pharos_server_http::server_identity::tenant_bridge::IdentityTenantBridge {
                sessions: pharos_server_http::server_identity::tenant_bridge::BetterAuthSessions(
                    verify_auth,
                ),
                tenants: verify.tenants,
            },
        ),
    };
    use pharos_server::agents::Authority as _;
    assert!(
        live.membership_current(&tenant, &owner, &membership),
        "real synchronous membership bridge rejected live member"
    );
    let grant = client.put(format!("{path}/nodes/me/hitl-grants/g1")).header(header::HOST,"fixture.test").bearer_auth(&token).json(&json!({"revision":1,"channelId":channel,"sessionRef":"shared","expiresAt":now+300,"enabled":true,"allowedOperations":["hitl.read","hitl.answer","hitl.server_durable_transit"]})).send().await.unwrap();
    assert_eq!(grant.status(), 200);
    let ephemeral_grant = json!({"revision":1,"channelId":channel,"sessionRef":"shared","expiresAt":now+300,"enabled":true,"allowedOperations":["hitl.read","hitl.answer","hitl.server_ephemeral_transit"]});
    let response = client.put(format!("{path}/nodes/me/hitl-grants/g2")).header(header::HOST,"fixture.test").bearer_auth(&token).json(&ephemeral_grant).send().await.unwrap();
    assert_eq!(response.status(), if ephemeral_enabled { 200 } else { 403 });
    let card = client.post(format!("{path}/nodes/me/hitl-cards")).header(header::HOST,"fixture.test").bearer_auth(&token).json(&json!({"grantId":"g1","grantRevision":1,"channelId":channel,"sessionRef":"shared","kind":"approval","interactionId":"i1","revision":2,"fingerprint":"fingerprint"})).send().await.unwrap();
    assert_eq!(card.status(), 200);
    let scope = json!({"channelId":channel,"nodeId":binding.node_id,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"approval","interactionId":"i1","revision":2,"fingerprint":"fingerprint"});
    let outsider_read = client
        .post(format!("{path}/human-board/native/read"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &outsider_cookie)
        .header(header::ORIGIN, ORIGIN)
        .json(&scope)
        .send()
        .await
        .unwrap();
    assert_eq!(outsider_read.status(), 403);
    let removed = client
        .post(format!("{base}/auth/organization/remove-member"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &cookie)
        .header(header::ORIGIN, ORIGIN)
        .json(&json!({"organizationId":organization,"memberIdOrEmail":"outside@fixture.invalid"}))
        .send()
        .await
        .unwrap();
    assert_eq!(removed.status(), 200);
    let old_member = client
        .post(format!("{path}/human-board/native/read"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &outsider_cookie)
        .header(header::ORIGIN, ORIGIN)
        .json(&scope)
        .send()
        .await
        .unwrap();
    assert_eq!(old_member.status(), 403);
    let request = client
        .post(format!("{path}/human-board/native/read"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &cookie)
        .header(header::ORIGIN, ORIGIN)
        .json(&scope)
        .send()
        .await
        .unwrap();
    assert_eq!(request.status(), 200);
    let request: serde_json::Value = request.json().await.unwrap();
    let id = request["requestId"].as_str().unwrap();
    let claim = client
        .post(format!("{path}/nodes/me/hitl/read/claim"))
        .header(header::HOST, "fixture.test")
        .bearer_auth(&token)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    let response = client.post(format!("{path}/nodes/me/hitl/read/{id}/response")).header(header::HOST,"fixture.test").bearer_auth(&token).json(&json!({"epoch":claim["request"]["epoch"],"card":{"kind":"approval","interactionId":"i1","revision":2,"fingerprint":"fingerprint","state":"pending","deliveryState":"pending","withdrawn":false,"availableChoices":["allowedOnce"],"context":{"type":"toolPermission","toolName":"fixture","params":{}}}})).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let viewed = client
        .get(format!("{path}/human-board/native/read/{id}"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(viewed.status(), 200);
    let answer = json!({"channelId":channel,"nodeId":binding.node_id,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"approval","interactionId":"i1","revision":2,"fingerprint":"fingerprint","operationId":"operation-1","readRequestId":id,"expiresAt":now+120,"answer":{"decision":"allowedOnce"}});
    let bad_origin = client
        .post(format!("{path}/human-board/native/answers"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &cookie)
        .header(header::ORIGIN, "https://attacker.test")
        .json(&answer)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_origin.status(), 403);
    if !ephemeral_enabled {
        let mut secret_answer = answer.clone();
        secret_answer["operationId"] = json!("secret-mode-denied");
        secret_answer["transitMode"] = json!("ephemeral");
        let response = client.post(format!("{path}/human-board/native/answers")).header(header::HOST,"fixture.test").header(header::COOKIE,&cookie).header(header::ORIGIN,ORIGIN).json(&secret_answer).send().await.unwrap();
        assert_eq!(response.status(), 503);
        let absent = client.get(format!("{path}/human-board/native/answers/secret-mode-denied?channelId={channel}")).header(header::HOST,"fixture.test").header(header::COOKIE,&cookie).send().await.unwrap();
        assert_eq!(absent.status(), 404);
    }
    let accepted = client
        .post(format!("{path}/human-board/native/answers"))
        .header(header::HOST, "fixture.test")
        .header(header::COOKIE, &cookie)
        .header(header::ORIGIN, ORIGIN)
        .json(&answer)
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), 200);
    let leased = client
        .post(format!("{path}/nodes/me/hitl/claim"))
        .header(header::HOST, "fixture.test")
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(leased.status(), 200);
    let leased: serde_json::Value = leased.json().await.unwrap();
    assert_eq!(leased["command"]["operationId"], "operation-1");
    let epoch = &leased["command"]["leaseEpoch"];
    for (action, body) in [("start", json!({"leaseEpoch":epoch})), ("receipt", json!({"leaseEpoch":epoch,"status":"acknowledged"})), ("status", json!({"leaseEpoch":epoch}))] {
        let response = client.post(format!("{path}/nodes/me/hitl/operation-1/{action}")).header(header::HOST,"fixture.test").bearer_auth(&token).json(&body).send().await.unwrap();
        assert_eq!(response.status(), 200);
        let value: serde_json::Value = response.json().await.unwrap();
        assert_eq!(value["state"], if action == "start" { "started" } else { "acknowledged" });
    }
    let receipt = client.get(format!("{path}/human-board/native/answers/operation-1?channelId={channel}")).header(header::HOST,"fixture.test").header(header::COOKIE,&cookie).send().await.unwrap();
    assert_eq!(receipt.status(), 200);
    assert_eq!(receipt.json::<serde_json::Value>().await.unwrap()["state"], "acknowledged");
    stop.store(true, Ordering::Release);
    server.abort();
    let _ = server.await;
    assert_eq!(jobs.lock().unwrap().len(), 3);
    lifecycle.cancel_and_wait().await.unwrap();
    drop(pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root).unwrap());
    if ephemeral_enabled {
        let mut durable = pharos_server_host::HostConfig::new(ORIGIN).unwrap();
        durable.native_human_enabled = true;
        let lifecycle = pharos_server_host::host_lifecycle::HostLifecycle::from_config(&durable);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = pharos_server_host::router(root.clone(), web.clone(), SECRET.into(), durable).await.unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let url = format!("{base}/api/v1/tenants/{tenant}/nodes/me/hitl-grants/g2");
        let mut revoked = ephemeral_grant.clone(); revoked["revision"] = json!(2); revoked["enabled"] = json!(false);
        let response = client.put(&url).header(header::HOST,"fixture.test").bearer_auth(&token).json(&revoked).send().await.unwrap();
        assert_eq!(response.status(), 200);
        let db = rusqlite::Connection::open(root.join("catalog/tenants").join(&tenant).join("native-human-transit.sqlite3")).unwrap();
        let stored: (bool, bool, i64) = db.query_row("SELECT enabled, server_ephemeral, revision FROM hitl_grants WHERE tenant=?1 AND node=?2 AND grant_id='g2'", rusqlite::params![tenant, binding.node_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(stored, (false, true, 2));
        drop(db);
        let mut conflict = revoked.clone(); conflict["allowedOperations"] = json!(["hitl.read"]);
        let response = client.put(&url).header(header::HOST,"fixture.test").bearer_auth(&token).json(&conflict).send().await.unwrap();
        assert_eq!(response.status(), 409);
        let mut enabled = revoked.clone(); enabled["revision"] = json!(3); enabled["enabled"] = json!(true);
        let response = client.put(&url).header(header::HOST,"fixture.test").bearer_auth(&token).json(&enabled).send().await.unwrap();
        assert_eq!(response.status(), 403);
        task.abort(); let _ = task.await;
        lifecycle.cancel_and_wait().await.unwrap();
        drop(pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root).unwrap());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_host_requires_offline_v2_upgrade() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = tmp.path().join("root");
    let web = tmp.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "fixture SPA").unwrap();
    let off = pharos_server_host::HostConfig::new(ORIGIN).unwrap();
    let status = initialize_new(&root, pharos_server_host::auth_config(SECRET.into(), &off), BootstrapOwner {
        email: "owner@fixture.invalid", name: "Owner", password: "SyntheticPassword123!",
        organization_name: "Fixture", organization_slug: "fixture",
    }).await.unwrap();
    let tid = TenantId::parse(&status.tenant_id.unwrap()).unwrap();
    let owner = status.owner_id.unwrap();
    let handles = open_ready(&root).await.unwrap();
    let (_, runtime) = handles.tenants.resolve(&owner, &tid).await.unwrap();
    let path = root.join("catalog/tenants").join(tid.as_str()).join("native-human-transit.sqlite3");
    // The file belongs exclusively to this disposable fixture, before any Host starts.
    std::fs::remove_file(&path).unwrap();
    drop(runtime.initialize_native_human_queue().unwrap());
    drop(runtime); drop(handles);
    let mut on = pharos_server_host::HostConfig::new(ORIGIN).unwrap();
    on.native_human_enabled = true;
    assert!(pharos_server_host::router(root.clone(), web.clone(), SECRET.into(), on).await.is_err());
    let lifecycle = pharos_server_host::host_lifecycle::HostLifecycle::from_config(&off);
    let app = pharos_server_host::router(root.clone(), web, SECRET.into(), off).await.unwrap();
    assert!(matches!(
        pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root),
        Err(pharos_server::Error::Conflict)
    ));
    drop(app);
    lifecycle.cancel_and_wait().await.unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(version, 1);
    drop(db);
    drop(pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(&root).unwrap());
}
