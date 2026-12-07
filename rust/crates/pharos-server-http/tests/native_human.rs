#![cfg(feature = "server-identity")]
//! Real loopback HTTP and SQLite, with synthetic identities and membership authority.
use async_trait::async_trait;
use axum::http::{HeaderMap, header};
use ed25519_dalek::{Signer, SigningKey};
use pharos_api::identity::ServerPrincipal;
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::{
    TenantCatalog,
    collaboration::{ChatActor, ChatActorKind},
    nodes::NodeStore,
    tenant_access::{MembershipAuthority, TenantAccess},
    tenant_directory::{Directory, PublishedSession},
};
use pharos_server_http::{
    server_identity::{
        ReadError,
        tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
    },
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Default)]
struct Authority(
    Arc<Mutex<HashMap<(String, String), String>>>,
    Arc<std::sync::atomic::AtomicBool>,
);
impl MembershipAuthority for Authority {
    type Error = ();
    async fn membership_id(&self, p: &str, o: &str) -> Result<Option<String>, ()> {
        if self.1.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(());
        }
        Ok(self.0.lock().unwrap().get(&(p.into(), o.into())).cloned())
    }
    async fn is_member(&self, p: &str, o: &str) -> Result<bool, ()> {
        if self.1.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(());
        }
        Ok(self.0.lock().unwrap().contains_key(&(p.into(), o.into())))
    }
    async fn organizations_for(&self, p: &str) -> Result<Vec<String>, ()> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .keys()
            .filter(|(user, _)| user == p)
            .map(|(_, org)| org.clone())
            .collect())
    }
}
struct Sessions;
#[async_trait]
impl SessionAuthenticator for Sessions {
    async fn authenticate(&self, h: &HeaderMap) -> Result<ServerPrincipal, ReadError> {
        let cookie = h
            .get(header::COOKIE)
            .and_then(|x| x.to_str().ok())
            .ok_or(ReadError::Unauthenticated)?;
        let p = cookie
            .strip_prefix("fixture=")
            .ok_or(ReadError::Unauthenticated)?;
        if !["alice", "bob", "carol"].contains(&p) {
            return Err(ReadError::Unauthenticated);
        }
        Ok(ServerPrincipal { id: p.into(), display_name: None })
    }
}
fn actor(p: &str, m: &str) -> ChatActor {
    ChatActor {
        kind: ChatActorKind::User,
        actor_id: p.into(),
        owner_principal_id: p.into(),
        membership_instance: m.into(),
        session_ref: None,
    }
}
fn enroll(
    nodes: &NodeStore,
    tenant: &str,
    principal: &str,
    membership: &str,
    seed: u8,
) -> (String, String) {
    let challenge = nodes
        .challenge(tenant, principal, "https://fixture.test")
        .unwrap();
    let key = SigningKey::from_bytes(&[seed; 32]);
    let proof = EnrollmentProof {
        version: 1,
        server_origin: "https://fixture.test".into(),
        tenant: tenant.into(),
        principal: principal.into(),
        challenge_id: challenge.id,
        nonce: challenge.nonce,
        expires_at: challenge.expires_at,
        local_node_id: format!("fixture-node-{seed}"),
        public_key: hex::encode(key.verifying_key().as_bytes()),
    };
    let signature = hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
    let (binding, token) = nodes
        .enroll(
            tenant,
            principal,
            "https://fixture.test",
            &proof,
            &signature,
            membership,
        )
        .unwrap();
    (binding.node_id, token)
}
/// Captures only synthetic request bodies and response JSON; credentials and
/// headers other than Cache-Control are deliberately excluded.
async fn capture_native(
    rows: &mut Vec<serde_json::Value>,
    operation: &str,
    response: reqwest::Response,
    request: serde_json::Value,
) -> serde_json::Value {
    let status = response.status().as_u16();
    let cache = response
        .headers()
        .get(reqwest::header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let value: serde_json::Value = response.json().await.expect("native response JSON");
    rows.push(serde_json::json!({"operationId":operation,"status":status,"cacheControl":cache,"request":request,"response":value}));
    value
}

#[tokio::test]
async fn scoped_node_poll_and_human_response_survive_lost_ack() {
    let mut captures = Vec::new();
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        root.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    authority
        .0
        .lock()
        .unwrap()
        .insert(("bob".into(), "org".into()), "member-2".into());
    let access = TenantAccess::initialize(
        catalog,
        root.path().join("mapping.sqlite"),
        authority.clone(),
    )
    .unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    Directory::open(&rt).unwrap();
    rt.native_human_queue().unwrap();
    let chat = rt.collaboration().unwrap();
    let ch = chat
        .create_channel(&actor("alice", "member-1"), "k", "Channel")
        .unwrap()
        .channel_id;
    chat.set_member(
        &actor("alice", "member-1"),
        &ch,
        &actor("bob", "member-2"),
        "member",
        true,
    )
    .unwrap();
    let nodes = NodeStore::initialize(root.path().join("nodes.sqlite")).unwrap();
    let (node, token) = enroll(&nodes, tenant.as_str(), "alice", "member-1", 7);
    Directory::open(&rt)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: node.clone(),
            session_ref: "shared".into(),
            owner: "alice".into(),
            membership: "member-1".into(),
            name: "fixture".into(),
            provider: None,
            project: None,
            channels: vec![ch.clone()],
        })
        .unwrap();
    // Fresh identity provisioning creates a v2 queue. The v2 coordinator is
    // required even for durable-only grants; ephemeral remains explicitly off.
    drop(rt.native_human_queue_v2().unwrap());
    let lease = pharos_server::maintenance::NativeHumanExclusiveLease::acquire(root.path()).unwrap();
    let coordinator = Arc::new(pharos_server::native_human_queue::SecretTransitService::new(lease, 4, 65536).unwrap());
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            pharos_server_http::native_human::router_with_coordinator(
                bridge,
                nodes,
                ["https://fixture.test".to_string()].into_iter().collect(),
                Arc::new(pharos_server::native_human_read::Relay::default()),
                Some(coordinator),
                false,
            ),
        )
        .await
        .unwrap()
    });
    let client = reqwest::Client::new();
    let base = format!("http://{addr}/api/v1/tenants/{}", tenant.as_str());
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let grant_body = serde_json::json!({"revision":1,"channelId":ch,"sessionRef":"shared","expiresAt":time+300,"enabled":true,"allowedOperations":["hitl.read","hitl.answer","hitl.server_durable_transit"]});
    let ng = client
        .put(format!("{base}/nodes/me/hitl-grants/g1"))
        .bearer_auth(&token)
        .json(&grant_body)
        .send()
        .await
        .unwrap();
    assert_eq!(ng.status(), 200);
    capture_native(&mut captures, "publishNativeHumanGrant", ng, grant_body).await;
    let card=client.post(format!("{base}/nodes/me/hitl-cards")).bearer_auth(&token).json(&serde_json::json!({"grantId":"g1","grantRevision":1,"channelId":ch,"sessionRef":"shared","kind":"approval","interactionId":"i1","revision":2,"fingerprint":"fingerprint"})).send().await.unwrap();
    assert_eq!(card.status(), 200);
    capture_native(&mut captures,"publishNativeHumanCard",card,serde_json::json!({"grantId":"g1","grantRevision":1,"channelId":ch,"sessionRef":"shared","kind":"approval","interactionId":"i1","revision":2,"fingerprint":"fingerprint"})).await;
    let no_origin = client
        .get(format!("{base}/human-board/native?channelId={ch}"))
        .header("cookie", "fixture=alice")
        .send()
        .await
        .unwrap();
    assert_eq!(no_origin.status(), 200);
    capture_native(
        &mut captures,
        "listNativeHumanCards",
        no_origin,
        serde_json::Value::Null,
    )
    .await;
    let wrong_origin = client
        .get(format!("{base}/human-board/native?channelId={ch}"))
        .header("cookie", "fixture=alice")
        .header("origin", "https://foreign.test")
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_origin.status(), 403);
    let mixed = client
        .get(format!("{base}/human-board/native?channelId={ch}"))
        .header("cookie", "fixture=alice")
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(mixed.status(), 401);
    let scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"approval","interactionId":"i1","revision":2,"fingerprint":"fingerprint"});
    let requested = client
        .post(format!("{base}/human-board/native/read"))
        .header("cookie", "fixture=alice")
        .header("origin", "https://fixture.test")
        .json(&scope)
        .send()
        .await
        .unwrap();
    assert_eq!(requested.status(), 200);
    let requested = capture_native(
        &mut captures,
        "requestNativeHumanRead",
        requested,
        scope.clone(),
    )
    .await;
    let read_id = requested["requestId"].as_str().unwrap();
    let pending = client
        .get(format!("{base}/human-board/native/read/{read_id}"))
        .header("cookie", "fixture=alice")
        .send()
        .await
        .unwrap();
    assert_eq!(pending.status(), 200);
    capture_native(
        &mut captures,
        "takeNativeHumanRead",
        pending,
        serde_json::Value::Null,
    )
    .await;
    let read_claim = client
        .post(format!("{base}/nodes/me/hitl/read/claim"))
        .bearer_auth(&token)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(read_claim.status(), 200);
    let read_claim = capture_native(
        &mut captures,
        "claimNativeHumanRead",
        read_claim,
        serde_json::json!({}),
    )
    .await;
    assert_eq!(read_claim["request"]["requestId"], read_id);
    let read_response=client.post(format!("{base}/nodes/me/hitl/read/{read_id}/response")).bearer_auth(&token).json(&serde_json::json!({"epoch":read_claim["request"]["epoch"],"card":{"kind":"approval","interactionId":"i1","revision":2,"fingerprint":"fingerprint","state":"pending","deliveryState":"pending","withdrawn":false,"availableChoices":["allowedOnce"],"context":{"type":"toolPermission","toolName":"fixture-tool","params":{"path":"/explicitly-shared"}}}})).send().await.unwrap();
    assert_eq!(read_response.status(), 200);
    capture_native(&mut captures,"completeNativeHumanRead",read_response,serde_json::json!({"epoch":read_claim["request"]["epoch"],"card":{"kind":"approval","interactionId":"i1","revision":2,"fingerprint":"fingerprint","state":"pending","deliveryState":"pending","withdrawn":false,"availableChoices":["allowedOnce"],"context":{"type":"toolPermission","toolName":"fixture-tool","params":{"path":"/explicitly-shared"}}}})).await;
    let read = client
        .get(format!("{base}/human-board/native/read/{read_id}"))
        .header("cookie", "fixture=alice")
        .send()
        .await
        .unwrap();
    assert_eq!(read.status(), 200);
    let read = capture_native(
        &mut captures,
        "takeNativeHumanRead",
        read,
        serde_json::Value::Null,
    )
    .await;
    assert_eq!(read["card"]["context"]["toolName"], "fixture-tool");
    // Independent synthetic question card through the authenticated read relay.
    let question_projection = serde_json::json!({"grantId":"g1","grantRevision":1,"channelId":ch,"sessionRef":"shared","kind":"question","interactionId":"option-i","revision":1,"fingerprint":"option-fp"});
    let published = client.post(format!("{base}/nodes/me/hitl-cards")).bearer_auth(&token).json(&question_projection).send().await.unwrap();
    assert_eq!(published.status(), 200);
    let question_scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"question","interactionId":"option-i","revision":1,"fingerprint":"option-fp"});
    let requested = client.post(format!("{base}/human-board/native/read")).header("cookie", "fixture=alice").header("origin", "https://fixture.test").json(&question_scope).send().await.unwrap();
    assert_eq!(requested.status(), 200);
    let request: serde_json::Value = requested.json().await.unwrap();
    let question_read_id = request["requestId"].as_str().unwrap();
    let claimed = client.post(format!("{base}/nodes/me/hitl/read/claim")).bearer_auth(&token).json(&serde_json::json!({})).send().await.unwrap();
    assert_eq!(claimed.status(), 200);
    let claim: serde_json::Value = claimed.json().await.unwrap();
    assert_eq!(claim["request"]["requestId"], question_read_id);
    let completion = serde_json::json!({"epoch":claim["request"]["epoch"],"card":{"kind":"question","interactionId":"option-i","revision":1,"fingerprint":"option-fp","state":"pending","deliveryState":"pending","withdrawn":false,"context":{"type":"question","intent":"choice","isBlocking":true,"questions":[{"id":"q1","prompt":"Choose","options":[{"id":"a","label":"Alpha","description":{"nested":[true,2,null]},"discarded":"drop"},{"id":"b","label":"Beta","description":["synthetic",false]},{"id":"c","label":"Gamma","description":null},{"id":"d","label":"Delta","description":42},{"id":"e","label":"Epsilon","description":"Synthetic"}],"multiSelect":false,"allowFreeText":false,"secret":false}]}}});
    let completed = client.post(format!("{base}/nodes/me/hitl/read/{question_read_id}/response")).bearer_auth(&token).json(&completion).send().await.unwrap();
    assert_eq!(completed.status(), 200);
    let wrong_human = client.get(format!("{base}/human-board/native/read/{question_read_id}")).header("cookie", "fixture=bob").send().await.unwrap();
    assert_eq!(wrong_human.status(), 403);
    let ready = client.get(format!("{base}/human-board/native/read/{question_read_id}")).header("cookie", "fixture=alice").send().await.unwrap();
    assert_eq!(ready.status(), 200);
    let content_type = ready.headers().get(header::CONTENT_TYPE).unwrap().to_str().unwrap().to_owned();
    assert_eq!(content_type.split(';').next(), Some("application/json"));
    let ready = capture_native(&mut captures, "takeNativeHumanRead", ready, serde_json::Value::Null).await;
    captures.last_mut().unwrap()["contentType"] = serde_json::json!(content_type);
    assert_eq!(captures.last().unwrap()["cacheControl"], "no-store");
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["card"]["context"]["questions"][0]["options"], serde_json::json!([{"id":"a","label":"Alpha","description":{"nested":[true,2,null]}},{"id":"b","label":"Beta","description":["synthetic",false]},{"id":"c","label":"Gamma","description":null},{"id":"d","label":"Delta","description":42},{"id":"e","label":"Epsilon","description":"Synthetic"}]));
    let repeated = client.get(format!("{base}/human-board/native/read/{question_read_id}")).header("cookie", "fixture=alice").send().await.unwrap();
    assert_eq!(repeated.status(), 503);
    let answer = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"approval","interactionId":"i1","revision":2,"fingerprint":"fingerprint","operationId":"op","readRequestId":read_id,"expiresAt":time+120,"answer":{"decision":"allowedOnce"}});
    let mut no_permit = answer.clone();
    no_permit["readRequestId"] = serde_json::json!("not-a-permit");
    let no_permit_response = client
        .post(format!("{base}/human-board/native/answers"))
        .header("cookie", "fixture=alice")
        .header("origin", "https://fixture.test")
        .json(&no_permit)
        .send()
        .await
        .unwrap();
    // A missing in-memory permit may indicate a restart or expiry; an existing
    // permit used by the wrong human or for a secret answer is denied (403).
    assert_eq!(no_permit_response.status(), 503);
    capture_native(
        &mut captures,
        "enqueueNativeHumanAnswer",
        no_permit_response,
        no_permit,
    )
    .await;
    let bob = client
        .post(format!("{base}/human-board/native/answers"))
        .header("cookie", "fixture=bob")
        .header("origin", "https://fixture.test")
        .json(&answer)
        .send()
        .await
        .unwrap();
    assert_eq!(bob.status(), 403);
    capture_native(
        &mut captures,
        "enqueueNativeHumanAnswer",
        bob,
        answer.clone(),
    )
    .await;
    let sent = client
        .post(format!("{base}/human-board/native/answers"))
        .header("cookie", "fixture=alice")
        .header("origin", "https://fixture.test")
        .json(&answer)
        .send()
        .await
        .unwrap();
    assert_eq!(sent.status(), 200);
    capture_native(
        &mut captures,
        "enqueueNativeHumanAnswer",
        sent,
        answer.clone(),
    )
    .await;
    let leased = client
        .post(format!("{base}/nodes/me/hitl/claim"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(leased.status(), 200);
    let leased = capture_native(
        &mut captures,
        "claimNativeHumanAnswer",
        leased,
        serde_json::json!({}),
    )
    .await;
    assert_eq!(leased["command"]["operationId"], "op");
    let epoch = leased["command"]["leaseEpoch"].as_i64().unwrap();
    let started = client
        .post(format!("{base}/nodes/me/hitl/op/start"))
        .bearer_auth(&token)
        .json(&serde_json::json!({"leaseEpoch":epoch}))
        .send()
        .await
        .unwrap();
    assert_eq!(started.status(), 200);
    capture_native(
        &mut captures,
        "updateNativeHumanAnswer",
        started,
        serde_json::json!({"leaseEpoch":epoch}),
    )
    .await;
    let status = client
        .post(format!("{base}/nodes/me/hitl/op/status"))
        .bearer_auth(&token)
        .json(&serde_json::json!({"leaseEpoch":epoch}))
        .send()
        .await
        .unwrap();
    assert_eq!(status.status(), 200);
    capture_native(
        &mut captures,
        "updateNativeHumanAnswer",
        status,
        serde_json::json!({"leaseEpoch":epoch}),
    )
    .await;
    let human_status = client
        .get(format!(
            "{base}/human-board/native/answers/op?channelId={ch}"
        ))
        .header("cookie", "fixture=alice")
        .send()
        .await
        .unwrap();
    assert_eq!(human_status.status(), 200);
    capture_native(
        &mut captures,
        "getNativeHumanAnswerStatus",
        human_status,
        serde_json::Value::Null,
    )
    .await;
    let replay = client
        .post(format!("{base}/nodes/me/hitl/claim"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    assert!(replay["command"].is_null());
    let receipt = client
        .post(format!("{base}/nodes/me/hitl/op/receipt"))
        .bearer_auth(&token)
        .json(&serde_json::json!({"leaseEpoch":epoch,"status":"acknowledged"}))
        .send()
        .await
        .unwrap();
    assert_eq!(receipt.status(), 200);
    capture_native(
        &mut captures,
        "updateNativeHumanAnswer",
        receipt,
        serde_json::json!({"leaseEpoch":epoch,"status":"acknowledged"}),
    )
    .await;
    let receipt = client
        .post(format!("{base}/nodes/me/hitl/op/receipt"))
        .bearer_auth(&token)
        .json(&serde_json::json!({"leaseEpoch":epoch,"status":"acknowledged"}))
        .send()
        .await
        .unwrap();
    assert_eq!(receipt.status(), 200);
    let secret_card=client.post(format!("{base}/nodes/me/hitl-cards")).bearer_auth(&token).json(&serde_json::json!({"grantId":"g1","grantRevision":1,"channelId":ch,"sessionRef":"shared","kind":"question","interactionId":"secret","revision":1,"fingerprint":"secret-fp"})).send().await.unwrap();
    assert_eq!(secret_card.status(), 200);
    let secret_scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"question","interactionId":"secret","revision":1,"fingerprint":"secret-fp"});
    let secret_read = client
        .post(format!("{base}/human-board/native/read"))
        .header("cookie", "fixture=alice")
        .header("origin", "https://fixture.test")
        .json(&secret_scope)
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    let secret_id = secret_read["requestId"].as_str().unwrap();
    let claim = client
        .post(format!("{base}/nodes/me/hitl/read/claim"))
        .bearer_auth(&token)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    let response=client.post(format!("{base}/nodes/me/hitl/read/{secret_id}/response")).bearer_auth(&token).json(&serde_json::json!({"epoch":claim["request"]["epoch"],"card":{"kind":"question","interactionId":"secret","revision":1,"fingerprint":"secret-fp","state":"pending","deliveryState":"pending","withdrawn":false,"context":{"type":"question","intent":"question","isBlocking":true,"questions":[{"id":"q","prompt":"Password","secret":true}]}}})).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let viewed = client
        .get(format!("{base}/human-board/native/read/{secret_id}"))
        .header("cookie", "fixture=alice")
        .send()
        .await
        .unwrap();
    assert_eq!(viewed.status(), 200);
    let secret_answer = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"question","interactionId":"secret","revision":1,"fingerprint":"secret-fp","operationId":"secret-op","readRequestId":secret_id,"expiresAt":time+120,"answer":{"outcome":"answered","answers":[{"questionId":"q","text":"NEVER_PERSIST_SECRET_7129"}]}});
    let rejected = client
        .post(format!("{base}/human-board/native/answers"))
        .header("cookie", "fixture=alice")
        .header("origin", "https://fixture.test")
        .json(&secret_answer)
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), 403);
    capture_native(
        &mut captures,
        "enqueueNativeHumanAnswer",
        rejected,
        serde_json::json!({"redacted":true}),
    )
    .await;
    let path = root
        .path()
        .join("catalog/tenants")
        .join(tenant.as_str())
        .join("native-human-transit.sqlite3");
    let raw = std::fs::read(path).unwrap();
    assert!(
        !raw.windows(b"NEVER_PERSIST_SECRET_7129".len())
            .any(|w| w == b"NEVER_PERSIST_SECRET_7129")
    );
    let public_card=client.post(format!("{base}/nodes/me/hitl-cards")).bearer_auth(&token).json(&serde_json::json!({"grantId":"g1","grantRevision":1,"channelId":ch,"sessionRef":"shared","kind":"question","interactionId":"public","revision":1,"fingerprint":"public-fp"})).send().await.unwrap();
    assert_eq!(public_card.status(), 200);
    let public_scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"question","interactionId":"public","revision":1,"fingerprint":"public-fp"});
    let read = client
        .post(format!("{base}/human-board/native/read"))
        .header("cookie", "fixture=alice")
        .header("origin", "https://fixture.test")
        .json(&public_scope)
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    let rid = read["requestId"].as_str().unwrap();
    let claim = client
        .post(format!("{base}/nodes/me/hitl/read/claim"))
        .bearer_auth(&token)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    let response=client.post(format!("{base}/nodes/me/hitl/read/{rid}/response")).bearer_auth(&token).json(&serde_json::json!({"epoch":claim["request"]["epoch"],"card":{"kind":"question","interactionId":"public","revision":1,"fingerprint":"public-fp","state":"pending","deliveryState":"pending","withdrawn":false,"context":{"type":"question","intent":"question","isBlocking":true,"questions":[{"id":"q","prompt":"Password","secret":false}]}}})).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        client
            .get(format!("{base}/human-board/native/read/{rid}"))
            .header("cookie", "fixture=alice")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let answer = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"question","interactionId":"public","revision":1,"fingerprint":"public-fp","operationId":"public-op","readRequestId":rid,"expiresAt":time+120,"answer":{"outcome":"answered","answers":[{"questionId":"q","text":"ordinary answer"}]}});
    assert_eq!(
        client
            .post(format!("{base}/human-board/native/answers"))
            .header("cookie", "fixture=alice")
            .header("origin", "https://fixture.test")
            .json(&answer)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    authority.1.store(true, std::sync::atomic::Ordering::SeqCst);
    let unavailable = client
        .get(format!("{base}/human-board/native?channelId={ch}"))
        .header("cookie", "fixture=alice")
        .send()
        .await
        .unwrap();
    assert_eq!(unavailable.status(), 503);
    capture_native(
        &mut captures,
        "listNativeHumanCards",
        unavailable,
        serde_json::Value::Null,
    )
    .await;
    authority
        .1
        .store(false, std::sync::atomic::Ordering::SeqCst);
    authority
        .0
        .lock()
        .unwrap()
        .remove(&("alice".into(), "org".into()));
    let denied = client
        .post(format!("{base}/nodes/me/hitl/claim"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), 403);
    if let Some(path) = std::env::var_os("PHAROS_NATIVE_HUMAN_RECEIPTS") {
        let path = std::path::PathBuf::from(path);
        assert!(path.is_absolute(), "receipt path must be absolute");
        let bytes = serde_json::to_vec_pretty(&captures).unwrap();
        assert!(
            !bytes
                .windows(b"NEVER_PERSIST_SECRET_7129".len())
                .any(|w| w == b"NEVER_PERSIST_SECRET_7129")
        );
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
            .mode(0o600).open(path).unwrap();
        file.write_all(&bytes).unwrap();
    }
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

/// Explicitly run with prebuilt synthetic fixture binaries; never points at a
/// user's Node or Server. A missing binary is a failure, not a skipped pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires PHAROS_TEST_HITL_NODE_EXAMPLE and PHAROS_TEST_HITL_CLI"]
async fn actual_node_worker_reads_and_answers_through_server_router() {
    use std::{
        io::{BufRead, BufReader, Read},
        os::unix::fs::PermissionsExt,
        process::{Child, Command, Stdio},
    };
    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn private(path: &std::path::Path, value: &str) {
        std::fs::write(path, value).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn run_worker(
        cli: &str,
        device: &std::path::Path,
        grant: &std::path::Path,
        base: &str,
        token: &std::path::Path,
        journal: &std::path::Path,
    ) {
        let mut child = KillOnDrop(
            Command::new(cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(device)
                .arg("--grant-file")
                .arg(grant)
                .arg("--owner-base")
                .arg(base)
                .arg("--owner-token-file")
                .arg(token)
                .arg("--journal-dir")
                .arg(journal)
                .arg("--once")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .expect("launch synthetic worker"),
        );
        let stderr = child.0.stderr.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.take(65536).read_to_end(&mut bytes);
            bytes
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.0.try_wait().expect("wait for synthetic worker") {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.0.kill();
                let _ = child.0.wait();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        let stderr = reader.join().unwrap();
        assert!(
            status.is_some_and(|s| s.success()),
            "synthetic worker failed or timed out: {}",
            String::from_utf8_lossy(&stderr)
        );
    }
    let example = std::env::var("PHAROS_TEST_HITL_NODE_EXAMPLE")
        .expect("PHAROS_TEST_HITL_NODE_EXAMPLE must name prebuilt synthetic Node fixture");
    let cli = std::env::var("PHAROS_TEST_HITL_CLI")
        .expect("PHAROS_TEST_HITL_CLI must name prebuilt synthetic CLI");
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    let access =
        TenantAccess::initialize(catalog, root.path().join("mapping.sqlite"), authority).unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    Directory::open(&rt).unwrap();
    // New identity tenants provision v2; coordinator is needed for v2 grants
    // even when only durable transit is enabled.
    drop(rt.native_human_queue_v2().unwrap());
    let lease = pharos_server::maintenance::NativeHumanExclusiveLease::acquire(root.path()).unwrap();
    let coordinator = Arc::new(pharos_server::native_human_queue::SecretTransitService::new(lease, 4, 65536).unwrap());
    let ch = rt
        .collaboration()
        .unwrap()
        .create_channel(&actor("alice", "member-1"), "joint", "Synthetic")
        .unwrap()
        .channel_id;
    let nodes = NodeStore::initialize(root.path().join("nodes.sqlite")).unwrap();
    let (node, node_token) = enroll(&nodes, tenant.as_str(), "alice", "member-1", 42);
    Directory::open(&rt)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: node.clone(),
            session_ref: "shared".into(),
            owner: "alice".into(),
            membership: "member-1".into(),
            name: "synthetic".into(),
            provider: None,
            project: None,
            channels: vec![ch.clone()],
        })
        .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            pharos_server_http::native_human::router_with_coordinator(
                bridge,
                nodes,
                ["https://fixture.test".to_string()].into_iter().collect(),
                Arc::new(pharos_server::native_human_read::Relay::default()),
                Some(coordinator),
                false,
            ),
        )
        .await
        .unwrap()
    });
    let server_root = format!("http://{addr}/");
    let base = format!("{}api/v1/tenants/{}", server_root, tenant.as_str());
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let grant = root.path().join("hitl-grant.json");
    let device = root.path().join("device.json");
    let token = root.path().join("owner-token");
    let journal = root.path().join("journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    private(&grant,&serde_json::json!({"grantId":"g1","revision":1,"enabled":true,"expiresAt":time+300,"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","sessionId":"fake-session-1","ownerPrincipal":"alice","capabilities":["hitl.read","hitl.answer","hitl.server_durable_transit"]}).to_string());
    private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
    private(&token, "synthetic-owner-token");
    let mut child = KillOnDrop(
        Command::new(example)
            .arg(root.path().join("node"))
            .arg(&grant)
            .arg(&node)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("launch synthetic Node"),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let ready_thread = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = ready_tx.send(result.map(|_| line));
    });
    let first = match ready_rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(line)) => line,
        _ => {
            let _ = child.0.kill();
            let _ = child.0.wait();
            let _ = ready_thread.join();
            panic!("synthetic Node readiness timed out or failed");
        }
    };
    ready_thread.join().unwrap();
    let info: serde_json::Value =
        serde_json::from_str(&first).expect("synthetic Node did not publish readiness JSON");
    let owner = info["base"].as_str().unwrap();
    let card = &info["cards"][0];
    run_worker(&cli, &device, &grant, owner, &token, &journal);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"approval","interactionId":card["id"],"revision":card["revision"],"fingerprint":card["fingerprint"]});
    let mut missing_permit = scope.clone();
    let missing = missing_permit.as_object_mut().unwrap();
    missing.insert("operationId".into(), "no-permit".into());
    missing.insert("expiresAt".into(), (time + 120).into());
    missing.insert("answer".into(), serde_json::json!({"decision":"rejected"}));
    let denied = client
        .post(format!("{base}/human-board/native/answers"))
        .header("cookie", "fixture=alice")
        .header("origin", "https://fixture.test")
        .json(&missing_permit)
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), 400);
    let read = client
        .post(format!("{base}/human-board/native/read"))
        .header("cookie", "fixture=alice")
        .header("origin", "https://fixture.test")
        .json(&scope)
        .send()
        .await
        .unwrap();
    assert_eq!(read.status(), 200);
    let read_id = read.json::<serde_json::Value>().await.unwrap()["requestId"]
        .as_str()
        .unwrap()
        .to_owned();
    run_worker(&cli, &device, &grant, owner, &token, &journal);
    let viewed = client
        .get(format!("{base}/human-board/native/read/{read_id}"))
        .header("cookie", "fixture=alice")
        .send()
        .await
        .unwrap();
    assert_eq!(viewed.status(), 200);
    let viewed: serde_json::Value = viewed.json().await.unwrap();
    assert_eq!(viewed["state"], "ready");
    assert_eq!(viewed["card"]["fingerprint"], card["fingerprint"]);
    assert_eq!(
        viewed["card"]["context"]["params"]["command"],
        "SYNTHETIC_SELECTED_COMMAND"
    );
    let mut answer = scope.clone();
    let a = answer.as_object_mut().unwrap();
    a.insert("operationId".into(), "joint-op".into());
    a.insert("readRequestId".into(), read_id.into());
    a.insert("expiresAt".into(), (time + 120).into());
    a.insert("answer".into(), serde_json::json!({"decision":"rejected"}));
    let enqueued = client
        .post(format!("{base}/human-board/native/answers"))
        .header("cookie", "fixture=alice")
        .header("origin", "https://fixture.test")
        .json(&answer)
        .send()
        .await
        .unwrap();
    assert_eq!(enqueued.status(), 200);
    run_worker(&cli, &device, &grant, owner, &token, &journal);
    let receipt = client
        .get(format!(
            "{base}/human-board/native/answers/joint-op?channelId={ch}"
        ))
        .header("cookie", "fixture=alice")
        .send()
        .await
        .unwrap();
    assert_eq!(receipt.status(), 200);
    let receipt: serde_json::Value = receipt.json().await.unwrap();
    assert_eq!(receipt["state"], "sentUnconfirmed");
    let local: serde_json::Value =
        serde_json::from_slice(&std::fs::read(journal.join("hitl-joint-op.json")).unwrap())
            .unwrap();
    assert_eq!(local["status"], "sentUnconfirmed");
    assert!(local.get("command").is_none());
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

fn valid_redacted_command_shape(v: &serde_json::Value) -> bool {
    let Some(o)=v.as_object() else { return false };
    let fields=["channelId","nodeId","sessionRef","grantId","interactionId","fingerprint","operationId","readRequestId"];
    if !fields.iter().all(|k| o.get(*k).and_then(|x|x.as_str()).is_some_and(|x| !x.is_empty() && x.len()<=512)) || !["grantRevision","revision"].iter().all(|k|o.get(*k).and_then(|x|x.as_i64()).is_some_and(|x|x>0)) || o.get("expiresAt").and_then(|x|x.as_i64()).is_none() { return false; }
    let Some(kind)=o.get("kind").and_then(|x|x.as_str()) else { return false }; let Some(mode)=o.get("transitMode").and_then(|x|x.as_str()) else { return false };
    if !matches!(kind,"approval"|"question") || !matches!(mode,"serverDurable"|"ephemeral") { return false; }
    let Some(answer)=o.get("answer").and_then(|x|x.as_object()) else { return false };
    let key=if kind=="question" {
        if answer.len()!=2 || !answer.contains_key("answers") || !answer.get("outcome").and_then(|x|x.as_str()).is_some_and(|x| if mode=="ephemeral" {x=="answered"} else {matches!(x,"answered"|"skipped"|"cancelled"|"timedOut")}) { return false; } "answers"
    } else {
        if !answer.get("decision").and_then(|x|x.as_str()).is_some_and(|x|matches!(x,"allowedOnce"|"allowedSession"|"allowedAlways"|"rejected"|"cancelled"|"skipped")) {return false;}
        if mode=="serverDurable" {return answer.len()==1;} if answer.len()!=2 || !answer.contains_key("questionnaireAnswers") {return false;} "questionnaireAnswers"
    };
    let Some(items)=answer.get(key).and_then(|x|x.as_array()) else {return false};
    items.len()<=64 && items.iter().all(|v| v.as_object().is_some_and(|item| item.keys().all(|k|matches!(k.as_str(),"questionId"|"selected"|"text")) && item.get("questionId").and_then(|x|x.as_str()).is_some_and(|x| !x.is_empty() && x.len()<=512) && item.get("text").is_none_or(|x|x.as_str().is_some_and(|x|x.len()<=4096)) && item.get("selected").is_none_or(|x|x.as_array().is_some_and(|a|a.len()<=64 && a.iter().all(|x|x.as_str().is_some_and(|x|x.len()<=512))))))
}
#[tokio::test]
async fn ephemeral_http_both_card_shapes_are_scoped_and_consumed_once() {
    use pharos_server::{
        maintenance::{ExclusiveMaintenanceLease, NativeHumanExclusiveLease},
        native_human_queue::{SecretTransitService, migrate_v1_to_v2},
    };
    use pharos_server_http::native_human::router_with_ephemeral_service;
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    authority
        .0
        .lock()
        .unwrap()
        .insert(("bob".into(), "org".into()), "member-2".into());
    let access =
        TenantAccess::initialize(catalog, root.path().join("mapping.sqlite"), authority).unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    let chat = rt.collaboration().unwrap();
    let channel = chat
        .create_channel(&actor("alice", "member-1"), "ephemeral", "Channel")
        .unwrap()
        .channel_id;
    chat.set_member(
        &actor("alice", "member-1"),
        &channel,
        &actor("bob", "member-2"),
        "member",
        true,
    )
    .unwrap();
    let nodes = NodeStore::initialize(root.path().join("nodes.sqlite")).unwrap();
    let (node, token) = enroll(&nodes, tenant.as_str(), "alice", "member-1", 31);
    Directory::open(&rt)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: node.clone(),
            session_ref: "shared".into(),
            owner: "alice".into(),
            membership: "member-1".into(),
            name: "fixture".into(),
            provider: None,
            project: None,
            channels: vec![channel.clone()],
        })
        .unwrap();
    // Fresh provisioning must already have explicitly created a strict v2 queue.
    rt.native_human_queue_v2().unwrap();
    let lease = NativeHumanExclusiveLease::acquire(root.path()).unwrap();
    let service = Arc::new(SecretTransitService::new(lease, 4, 65536).unwrap());
    let sweep = service.clone();
    let mut captures = Vec::new();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            router_with_ephemeral_service(
                bridge,
                nodes,
                ["https://fixture.test".to_owned()].into_iter().collect(),
                Arc::new(pharos_server::native_human_read::Relay::default()),
                Some(service),
            ),
        )
        .await
        .unwrap()
    });
    let client = reqwest::Client::new();
    let base = format!("http://{addr}/api/v1/tenants/{}", tenant.as_str());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let g = client.put(format!("{base}/nodes/me/hitl-grants/g1")).bearer_auth(&token).json(&serde_json::json!({"revision":1,"channelId":channel,"sessionRef":"shared","expiresAt":now+300,"enabled":true,"allowedOperations":["hitl.read","hitl.answer","hitl.server_durable_transit","hitl.server_ephemeral_transit"]})).send().await.unwrap();
    assert_eq!(g.status(), 200);
    let g_cache = g
        .headers()
        .get(reqwest::header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let g_json: serde_json::Value = g.json().await.unwrap();
    captures.push(serde_json::json!({"operationId":"publishNativeHumanGrant","status":200,"cacheControl":g_cache,"request":{"revision":1,"channelId":channel,"sessionRef":"shared","expiresAt":now+300,"enabled":true,"allowedOperations":["hitl.read","hitl.answer","hitl.server_durable_transit","hitl.server_ephemeral_transit"]},"response":g_json}));
    for (kind, mode, expires) in [
        ("question", "ephemeral", false),
        ("approval", "ephemeral", false),
        ("question", "serverDurable", false),
        ("question", "ephemeral", true),
    ] {
        let id = format!("{kind}-{mode}-{expires}-card");
        let scope = serde_json::json!({"channelId":channel,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":kind,"interactionId":id,"revision":1,"fingerprint":"synthetic-fence"});
        let published = client
            .post(format!("{base}/nodes/me/hitl-cards"))
            .bearer_auth(&token)
            .json(&scope)
            .send()
            .await
            .unwrap();
        assert_eq!(published.status(), 200);
        let request = client
            .post(format!("{base}/human-board/native/read"))
            .header("cookie", "fixture=alice")
            .header("origin", "https://fixture.test")
            .json(&scope)
            .send()
            .await
            .unwrap();
        assert_eq!(request.status(), 200);
        let rid = request.json::<serde_json::Value>().await.unwrap()["requestId"]
            .as_str()
            .unwrap()
            .to_owned();
        let read = client
            .post(format!("{base}/nodes/me/hitl/read/claim"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(read.status(), 200);
        let epoch = read.json::<serde_json::Value>().await.unwrap()["request"]["epoch"]
            .as_i64()
            .unwrap();
        let context = if kind == "question" {
            serde_json::json!({"type":"question","intent":"question","isBlocking":true,"questions":[{"id":"secret","prompt":"Password","secret":mode=="ephemeral","allowFreeText":true}]})
        } else {
            serde_json::json!({"type":"structuredQuestionnaire","intent":"question","questions":[{"id":"secret","question":"Password","options":[],"isMultiSelect":false,"isSecret":true}]})
        };
        let response = client.post(format!("{base}/nodes/me/hitl/read/{rid}/response")).bearer_auth(&token).json(&serde_json::json!({"epoch":epoch,"card":{"kind":kind,"interactionId":id,"revision":1,"fingerprint":"synthetic-fence","state":"pending","deliveryState":"pending","withdrawn":false,"availableChoices":["allowedOnce"],"context":context}})).send().await.unwrap();
        assert_eq!(response.status(), 200);
        let foreign = client
            .get(format!("{base}/human-board/native/read/{rid}"))
            .header("cookie", "fixture=bob")
            .send()
            .await
            .unwrap();
        assert_eq!(foreign.status(), 403);
        let taken = client
            .get(format!("{base}/human-board/native/read/{rid}"))
            .header("cookie", "fixture=alice")
            .send()
            .await
            .unwrap();
        assert_eq!(taken.status(), 200);
        let text = if mode == "ephemeral" { "SYNTHETIC_SECRET_HTTP_4821" } else { "ordinary synthetic" };
        let answer = if kind == "question" {
            serde_json::json!({"outcome":"answered","answers":[{"questionId":"secret","text":text}]})
        } else {
            serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":[{"questionId":"secret","text":"SYNTHETIC_SECRET_HTTP_4821"}]})
        };
        let mut command = scope.clone();
        let operation = format!("{kind}-{mode}-{expires}-op");
        command["operationId"] = serde_json::json!(operation);
        command["readRequestId"] = serde_json::json!(rid);
        command["expiresAt"] = serde_json::json!(now + 20);
        command["answer"] = answer;
        command["transitMode"] = serde_json::json!(mode);
        assert!(valid_redacted_command_shape(&command), "invalid native request shape");
        let queued = client
            .post(format!("{base}/human-board/native/answers"))
            .header("cookie", "fixture=alice")
            .header("origin", "https://fixture.test")
            .json(&command)
            .send()
            .await
            .unwrap();
        assert_eq!(queued.status(), 200);
        // Validate secret-bearing request while resident in memory; never print its contents.
        assert_eq!(command["transitMode"], mode);
        assert_eq!(command["kind"], kind);
        assert_eq!(
            command["answer"][if kind == "approval" {
                "questionnaireAnswers"
            } else {
                "answers"
            }][0]["questionId"],
            "secret"
        );
        let cache = queued
            .headers()
            .get(reqwest::header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let response: serde_json::Value = queued.json().await.unwrap();
        captures.push(serde_json::json!({"operationId":"enqueueNativeHumanAnswer","status":200,"cacheControl":cache,"request":{"redacted":true},"requestValidation":"shape-checked-in-memory","response":response}));
        if expires {
            sweep.sweep(now + 31).unwrap();
            let status = client
                .get(format!(
                    "{base}/human-board/native/answers/{operation}?channelId={channel}"
                ))
                .header("cookie", "fixture=alice")
                .send()
                .await
                .unwrap();
            assert_eq!(status.status(), 200);
            let cache = status
                .headers()
                .get(reqwest::header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned();
            let response: serde_json::Value = status.json().await.unwrap();
            assert_eq!(response["state"], "not_sent");
            captures.push(serde_json::json!({"operationId":"getNativeHumanAnswerStatus","status":200,"cacheControl":cache,"request":null,"response":response}));
            continue;
        }
        let received = client
            .post(format!("{base}/nodes/me/hitl/claim"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(received.status(), 200);
        let cache = received
            .headers()
            .get(reqwest::header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let received = received.json::<serde_json::Value>().await.unwrap();
        assert_eq!(received["command"]["transitMode"], mode);
        assert!(received["command"]["answer"] == command["answer"], "answer mismatch");
        let mut sanitized = received.clone();
        sanitized["command"]["answer"] = serde_json::json!({"redacted":true});
        captures.push(serde_json::json!({"operationId":"claimNativeHumanAnswer","status":200,"cacheControl":cache,"request":{},"response":sanitized,"responseRedacted":true}));
        let lease_epoch = received["command"]["leaseEpoch"].as_i64().unwrap();
        let second = client
            .post(format!("{base}/nodes/me/hitl/claim"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap();
        assert!(second["command"].is_null());
        let started = client
            .post(format!("{base}/nodes/me/hitl/{operation}/start"))
            .bearer_auth(&token)
            .json(&serde_json::json!({"leaseEpoch":lease_epoch}))
            .send()
            .await
            .unwrap();
        assert_eq!(started.status(), 200);
        let receipt = client
            .post(format!("{base}/nodes/me/hitl/{operation}/receipt"))
            .bearer_auth(&token)
            .json(&serde_json::json!({"leaseEpoch":lease_epoch,"status":"acknowledged"}))
            .send()
            .await
            .unwrap();
        assert_eq!(receipt.status(), 200);
        assert!(
            !receipt
                .text()
                .await
                .unwrap()
                .contains("SYNTHETIC_SECRET_HTTP_4821")
        );
    }
    if let Some(path) = std::env::var_os("PHAROS_NATIVE_DUAL_RECEIPTS") {
        let path = std::path::PathBuf::from(path);
        assert!(path.is_absolute());
        let bytes = serde_json::to_vec_pretty(&captures).unwrap();
        assert!(
            !bytes
                .windows(b"SYNTHETIC_SECRET_HTTP_4821".len())
                .any(|w| w == b"SYNTHETIC_SECRET_HTTP_4821")
        );
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
            .mode(0o600).open(path).unwrap();
        file.write_all(&bytes).unwrap();
    }
    server.abort();
    let stopped = server.await;
    assert!(stopped.is_err_and(|error| error.is_cancelled()));
    let db = root
        .path()
        .join("catalog/tenants")
        .join(tenant.as_str())
        .join("native-human-transit.sqlite3");
    let marker = b"SYNTHETIC_SECRET_HTTP_4821";
    let digest_hex = "7589646623b646e02f80057065d5cbc52ae52b3d8f8cc2ca45248d2a52d46c19";
    let digest = hex::decode(digest_hex).unwrap();
    for suffix in ["", "-wal", "-journal", "-shm"] {
        let path = format!("{}{suffix}", db.display());
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if suffix != "" && error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("cannot read persistence artifact {path}: {error}"),
        };
        if suffix == "" {
            assert!(!bytes.is_empty(), "empty main database {path}");
        }
        assert!(!bytes.windows(marker.len()).any(|w| w == marker));
        assert!(!bytes.windows(digest.len()).any(|w| w == digest.as_slice()));
        assert!(
            !bytes
                .windows(digest_hex.len())
                .any(|w| w == digest_hex.as_bytes())
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE and PHAROS_TEST_EPHEMERAL_CLI"]
async fn ephemeral_actual_worker_owner_and_server_route_never_persist_answers() {
    use std::{
        io::{BufRead, BufReader, Read},
        os::unix::fs::PermissionsExt,
        process::{Child, Command, Stdio},
    };
    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn private(path: &std::path::Path, value: &str) {
        std::fs::write(path, value).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn run_worker(
        cli: &str,
        device: &std::path::Path,
        grant: &std::path::Path,
        base: &str,
        token: &std::path::Path,
        journal: &std::path::Path,
    ) {
        let mut child = KillOnDrop(
            Command::new(cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(device)
                .arg("--grant-file")
                .arg(grant)
                .arg("--owner-base")
                .arg(base)
                .arg("--owner-token-file")
                .arg(token)
                .arg("--journal-dir")
                .arg(journal)
                .arg("--once")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .expect("launch synthetic worker"),
        );
        let stderr = child.0.stderr.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.take(65536).read_to_end(&mut bytes);
            bytes
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.0.try_wait().expect("wait for synthetic worker") {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.0.kill();
                let _ = child.0.wait();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        let stderr = reader.join().unwrap();
        assert!(
            status.is_some_and(|s| s.success()),
            "synthetic worker failed or timed out: {}",
            String::from_utf8_lossy(&stderr)
        );
    }
    let example = std::env::var("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE")
        .expect("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE must name prebuilt synthetic Node fixture");
    let cli = std::env::var("PHAROS_TEST_EPHEMERAL_CLI")
        .expect("PHAROS_TEST_EPHEMERAL_CLI must name prebuilt synthetic CLI");
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    let access =
        TenantAccess::initialize(catalog, root.path().join("mapping.sqlite"), authority).unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    Directory::open(&rt).unwrap();
    drop(rt.native_human_queue().unwrap());
    let migration = pharos_server::maintenance::ExclusiveMaintenanceLease::acquire(root.path()).unwrap();
    pharos_server::native_human_queue::migrate_v1_to_v2(&rt, &migration, &root.path().join("native-backup.sqlite")).unwrap();
    drop(migration);
    let lease = pharos_server::maintenance::NativeHumanExclusiveLease::acquire(root.path()).unwrap();
    let secret_service = Arc::new(pharos_server::native_human_queue::SecretTransitService::new(lease, 4, 65536).unwrap());
    let ch = rt
        .collaboration()
        .unwrap()
        .create_channel(&actor("alice", "member-1"), "joint", "Synthetic")
        .unwrap()
        .channel_id;
    let nodes = NodeStore::initialize(root.path().join("nodes.sqlite")).unwrap();
    let (node, node_token) = enroll(&nodes, tenant.as_str(), "alice", "member-1", 42);
    Directory::open(&rt)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: node.clone(),
            session_ref: "shared".into(),
            owner: "alice".into(),
            membership: "member-1".into(),
            name: "synthetic".into(),
            provider: None,
            project: None,
            channels: vec![ch.clone()],
        })
        .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            pharos_server_http::native_human::router_with_ephemeral_service(
                bridge,
                nodes,
                ["https://fixture.test".to_string()].into_iter().collect(),
                Arc::new(pharos_server::native_human_read::Relay::default()),
                Some(secret_service),
            ),
        )
        .await
        .unwrap()
    });
    let server_root = format!("http://{addr}/");
    let base = format!("{}api/v1/tenants/{}", server_root, tenant.as_str());
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let grant = root.path().join("hitl-grant.json");
    let device = root.path().join("device.json");
    let token = root.path().join("owner-token");
    let journal = root.path().join("journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    private(&grant,&serde_json::json!({"grantId":"g1","revision":1,"enabled":true,"expiresAt":time+300,"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","sessionId":"fake-session-1","ownerPrincipal":"alice","capabilities":["hitl.read","hitl.answer","hitl.server_ephemeral_transit"]}).to_string());
    private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
    private(&token, "synthetic-owner-token");
    let mut child = KillOnDrop(
        Command::new(example)
            .arg(root.path().join("node"))
            .arg(&grant)
            .arg(&node)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("launch synthetic Node"),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let ready_thread = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = ready_tx.send(result.map(|_| line));
    });
    let first = match ready_rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(line)) => line,
        _ => {
            let _ = child.0.kill();
            let _ = child.0.wait();
            let _ = ready_thread.join();
            panic!("synthetic Node readiness timed out or failed");
        }
    };
    ready_thread.join().unwrap();
    let info: serde_json::Value =
        serde_json::from_str(&first).expect("synthetic Node did not publish readiness JSON");
    let owner = info["base"].as_str().unwrap();
    run_worker(&cli, &device, &grant, owner, &token, &journal);
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(5)).build().unwrap();
    let cards = info["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 2);
    for (index, kind) in ["question", "approval"].into_iter().enumerate() {
        let card = cards.iter().find(|card| card["kind"] == kind).unwrap();
        let scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":kind,"interactionId":card["id"],"revision":card["revision"],"fingerprint":card["fingerprint"]});
        let read = client.post(format!("{base}/human-board/native/read")).header("cookie","fixture=alice").header("origin","https://fixture.test").json(&scope).send().await.unwrap();
        assert_eq!(read.status(), 200);
        let read_id = read.json::<serde_json::Value>().await.unwrap()["requestId"].as_str().unwrap().to_owned();
        run_worker(&cli, &device, &grant, owner, &token, &journal);
        let viewed = client.get(format!("{base}/human-board/native/read/{read_id}")).header("cookie","fixture=alice").send().await.unwrap();
        assert_eq!(viewed.status(), 200);
        assert_eq!(viewed.json::<serde_json::Value>().await.unwrap()["state"], "ready");
        let answers = serde_json::json!([{"questionId":"secret","selected":[],"text":"SYNTHETIC_EPHEMERAL_SECRET"},{"questionId":"other","selected":[],"text":"SYNTHETIC_EPHEMERAL_OTHER"}]);
        let payload = if kind == "question" { serde_json::json!({"outcome":"answered","answers":answers}) } else { serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":answers}) };
        let mut command = scope.clone();
        command["operationId"] = serde_json::json!(format!("{kind}-op"));
        command["readRequestId"] = serde_json::json!(read_id);
        command["expiresAt"] = serde_json::json!(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 20);
        command["transitMode"] = serde_json::json!("ephemeral");
        command["answer"] = payload;
        let queued = client.post(format!("{base}/human-board/native/answers")).header("cookie","fixture=alice").header("origin","https://fixture.test").json(&command).send().await.unwrap();
        assert_eq!(queued.status(), 200);
        run_worker(&cli, &device, &grant, owner, &token, &journal);
        let receipt = client.get(format!("{base}/human-board/native/answers/{kind}-op?channelId={ch}")).header("cookie","fixture=alice").send().await.unwrap();
        assert_eq!(receipt.status(),200);
        assert_eq!(receipt.json::<serde_json::Value>().await.unwrap()["state"],"sentUnconfirmed");
        let count = client.get(format!("{owner}__fixture/effects")).bearer_auth("synthetic-owner-token").send().await.unwrap().json::<serde_json::Value>().await.unwrap();
        assert_eq!(count["effects"], index + 1);
        let duplicate = client.post(format!("{base}/human-board/native/answers")).header("cookie","fixture=alice").header("origin","https://fixture.test").json(&command).send().await.unwrap();
        assert!(!duplicate.status().is_success());
        run_worker(&cli, &device, &grant, owner, &token, &journal);
        let count = client.get(format!("{owner}__fixture/effects")).bearer_auth("synthetic-owner-token").send().await.unwrap().json::<serde_json::Value>().await.unwrap();
        assert_eq!(count["effects"], index + 1);
    }
    server.abort();
    let _ = server.await;
    drop(child);
    let db = root.path().join("catalog/tenants").join(tenant.as_str()).join("native-human-transit.sqlite3");
    assert!(db.is_file(), "actual Server transit DB must exist");
    assert!(journal.join("hitl-question-op.json").is_file());
    assert!(journal.join("hitl-approval-op.json").is_file());
    fn digest(marker: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut child = Command::new("/usr/bin/shasum").args(["-a", "256"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(marker).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let digest = String::from_utf8(output.stdout).unwrap();
        hex::decode(digest.split_whitespace().next().unwrap()).unwrap()
    }
    let first = b"SYNTHETIC_EPHEMERAL_SECRET".as_slice();
    let second = b"SYNTHETIC_EPHEMERAL_OTHER".as_slice();
    let first_digest = digest(first); let second_digest = digest(second);
    let first_hex = hex::encode(&first_digest); let second_hex = hex::encode(&second_digest);
    let forbidden = [first, second, first_digest.as_slice(), second_digest.as_slice(), first_hex.as_bytes(), second_hex.as_bytes()];
    fn scan(dir: &std::path::Path, forbidden: &[&[u8]]) {
        for entry in std::fs::read_dir(dir).expect("inspect synthetic state directory") {
            let path = entry.expect("inspect synthetic state entry").path();
            let metadata = std::fs::symlink_metadata(&path).expect("inspect synthetic state metadata");
            assert!(!metadata.file_type().is_symlink(), "synthetic state must not contain symlinks");
            if metadata.is_dir() { scan(&path, forbidden); } else {
                assert!(metadata.is_file(), "unexpected synthetic state file type");
                let bytes = std::fs::read(&path).expect("read every synthetic state file");
                for marker in forbidden { assert!(!bytes.windows(marker.len()).any(|w| w == *marker), "sensitive marker persisted in synthetic state"); }
            }
        }
    }
    scan(root.path(), &forbidden);
}

#[path = "native_human_crash_proxy.rs"]
mod crash_proxy;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE and PHAROS_TEST_EPHEMERAL_CLI"]
async fn ephemeral_real_worker_process_crashes_never_replay() {
    use std::{
        io::{BufRead, BufReader},
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        process::{Child, Command, Stdio},
    };
    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn private(path: &std::path::Path, value: &str) {
        std::fs::write(path, value).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn log_file(dir: &std::path::Path, name: &str) -> std::fs::File {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join(name))
            .expect("create private synthetic log")
    }
    static RUN_NUMBER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn run_worker(
        cli: &str,
        device: &std::path::Path,
        grant: &std::path::Path,
        base: &str,
        token: &std::path::Path,
        journal: &std::path::Path,
    ) {
        let number = RUN_NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut child = KillOnDrop(
            Command::new(cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(device)
                .arg("--grant-file")
                .arg(grant)
                .arg("--owner-base")
                .arg(base)
                .arg("--owner-token-file")
                .arg(token)
                .arg("--journal-dir")
                .arg(journal)
                .arg("--once")
                .stdout(Stdio::from(log_file(
                    journal,
                    &format!("worker-{number}.stdout"),
                )))
                .stderr(Stdio::from(log_file(
                    journal,
                    &format!("worker-{number}.stderr"),
                )))
                .spawn()
                .expect("launch synthetic worker"),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.0.try_wait().expect("wait for synthetic worker") {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.0.kill();
                let _ = child.0.wait();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        assert!(
            status.is_some_and(|s| s.success()),
            "synthetic worker failed or timed out"
        );
    }
    let example = std::env::var("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE")
        .expect("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE must name prebuilt synthetic Node fixture");
    let cli = std::env::var("PHAROS_TEST_EPHEMERAL_CLI")
        .expect("PHAROS_TEST_EPHEMERAL_CLI must name prebuilt synthetic CLI");
    enum FixtureRoot { Temporary(tempfile::TempDir), Preserved(std::path::PathBuf) }
    impl FixtureRoot {
        fn path(&self) -> &std::path::Path {
            match self { Self::Temporary(root) => root.path(), Self::Preserved(path) => path }
        }
    }
    let root = match std::env::var_os("PHAROS_TEST_NATIVE_CRASH_EVIDENCE_ROOT") {
        Some(value) => {
            use std::os::unix::fs::DirBuilderExt;
            let path = std::path::PathBuf::from(value);
            assert!(path.is_absolute(), "synthetic evidence directory must be absolute");
            std::fs::DirBuilder::new().mode(0o700).create(&path).expect("synthetic evidence directory must be new");
            eprintln!("synthetic crash evidence preserved at {}", path.display());
            FixtureRoot::Preserved(path)
        }
        None => FixtureRoot::Temporary(tempfile::tempdir().unwrap()),
    };
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    let access =
        TenantAccess::initialize(catalog, root.path().join("mapping.sqlite"), authority).unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    Directory::open(&rt).unwrap();
    drop(rt.native_human_queue_v2().unwrap());
    let lease =
        pharos_server::maintenance::NativeHumanExclusiveLease::acquire(root.path()).unwrap();
    let secret_service = Arc::new(
        pharos_server::native_human_queue::SecretTransitService::new(lease, 4, 65536).unwrap(),
    );
    let sweep_service = secret_service.clone();
    let ch = rt
        .collaboration()
        .unwrap()
        .create_channel(&actor("alice", "member-1"), "joint", "Synthetic")
        .unwrap()
        .channel_id;
    let nodes = NodeStore::initialize(root.path().join("nodes.sqlite")).unwrap();
    let (node, node_token) = enroll(&nodes, tenant.as_str(), "alice", "member-1", 42);
    Directory::open(&rt)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: node.clone(),
            session_ref: "shared".into(),
            owner: "alice".into(),
            membership: "member-1".into(),
            name: "synthetic".into(),
            provider: None,
            project: None,
            channels: vec![ch.clone()],
        })
        .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            pharos_server_http::native_human::router_with_ephemeral_service(
                bridge,
                nodes,
                ["https://fixture.test".to_string()].into_iter().collect(),
                Arc::new(pharos_server::native_human_read::Relay::default()),
                Some(secret_service),
            ),
        )
        .await
        .unwrap()
    });
    let server_root = format!("http://{addr}/");
    let base = format!("{}api/v1/tenants/{}", server_root, tenant.as_str());
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let grant = root.path().join("hitl-grant.json");
    let device = root.path().join("device.json");
    let token = root.path().join("owner-token");
    let journal = root.path().join("journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    private(&grant,&serde_json::json!({"grantId":"g1","revision":1,"enabled":true,"expiresAt":time+300,"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","sessionId":"fake-session-1","ownerPrincipal":"alice","capabilities":["hitl.read","hitl.answer","hitl.server_ephemeral_transit"]}).to_string());
    private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
    private(&token, "synthetic-owner-token");
    let mut child = KillOnDrop(
        Command::new(example)
            .arg(root.path().join("node"))
            .arg(&grant)
            .arg(&node)
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log_file(root.path(), "owner.stderr")))
            .spawn()
            .expect("launch synthetic Node"),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let ready_thread = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = ready_tx.send(result.map(|_| line));
    });
    let first = match ready_rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(line)) => line,
        _ => {
            let _ = child.0.kill();
            let _ = child.0.wait();
            let _ = ready_thread.join();
            panic!("synthetic Node readiness timed out or failed");
        }
    };
    ready_thread.join().unwrap();
    private(&root.path().join("owner-ready.stdout"), &first);
    let info: serde_json::Value =
        serde_json::from_str(&first).expect("synthetic Node did not publish readiness JSON");
    let owner = info["base"].as_str().unwrap();
    run_worker(&cli, &device, &grant, owner, &token, &journal);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let cards = info["cards"].as_array().unwrap();
    let questions: Vec<_> = cards
        .iter()
        .filter(|card| card["kind"] == "question")
        .collect();
    let approval = cards
        .iter()
        .find(|card| card["kind"] == "approval")
        .unwrap();
    assert_eq!(questions.len(), 2);
    let cases = [
        ("claim-crash", "question", questions[0]),
        ("lost-ack", "approval", approval),
        ("effect-crash", "question", questions[1]),
    ];
    for (index, (op, kind, card)) in cases.into_iter().enumerate() {
        let scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":kind,"interactionId":card["id"],"revision":card["revision"],"fingerprint":card["fingerprint"]});
        let read = client
            .post(format!("{base}/human-board/native/read"))
            .header("cookie", "fixture=alice")
            .header("origin", "https://fixture.test")
            .json(&scope)
            .send()
            .await
            .unwrap();
        assert_eq!(read.status(), 200);
        let read_id = read.json::<serde_json::Value>().await.unwrap()["requestId"]
            .as_str()
            .unwrap()
            .to_owned();
        run_worker(&cli, &device, &grant, owner, &token, &journal);
        let viewed = client
            .get(format!("{base}/human-board/native/read/{read_id}"))
            .header("cookie", "fixture=alice")
            .send()
            .await
            .unwrap();
        assert_eq!(viewed.status(), 200);
        let answers = serde_json::json!([{"questionId":"secret","selected":[],"text":"SYNTHETIC_EPHEMERAL_SECRET"},{"questionId":"other","selected":[],"text":"SYNTHETIC_EPHEMERAL_OTHER"}]);
        let answer = if kind == "question" {
            serde_json::json!({"outcome":"answered","answers":answers})
        } else {
            serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":answers})
        };
        let mut command = scope.clone();
        command["operationId"] = op.into();
        command["readRequestId"] = read_id.into();
        command["expiresAt"] = serde_json::json!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 25
        );
        command["transitMode"] = "ephemeral".into();
        command["answer"] = answer;
        assert_eq!(
            client
                .post(format!("{base}/human-board/native/answers"))
                .header("cookie", "fixture=alice")
                .header("origin", "https://fixture.test")
                .json(&command)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        let proxy = if index < 2 {
            let target = if index == 0 {
                format!("/api/v1/tenants/{}/nodes/me/hitl/claim", tenant.as_str())
            } else {
                format!(
                    "/api/v1/tenants/{}/nodes/me/hitl/{op}/start",
                    tenant.as_str()
                )
            };
            Some(crash_proxy::HeldResponseProxy::start(addr, target).unwrap())
        } else {
            None
        };
        let endpoint = proxy
            .as_ref()
            .map(|p| p.base.as_str())
            .unwrap_or(&server_root);
        private(&device,&serde_json::json!({"base":endpoint,"origin":endpoint,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
        let mut worker = KillOnDrop(
            Command::new(&cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(&device)
                .arg("--grant-file")
                .arg(&grant)
                .arg("--owner-base")
                .arg(owner)
                .arg("--owner-token-file")
                .arg(&token)
                .arg("--journal-dir")
                .arg(&journal)
                .arg("--once")
                .stdin(Stdio::null())
                .stdout(Stdio::from(log_file(
                    &journal,
                    &format!("{op}-crash.stdout"),
                )))
                .stderr(Stdio::from(log_file(
                    &journal,
                    &format!("{op}-crash.stderr"),
                )))
                .spawn()
                .unwrap(),
        );
        if let Some(proxy) = &proxy {
            proxy
                .entered
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("upstream response was not reached");
        } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !root.path().join("node/effect-entered").exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "provider effect was not reached"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        let state = client
            .post(format!("{base}/nodes/me/hitl/{op}/status"))
            .bearer_auth(&node_token)
            .json(&serde_json::json!({"leaseEpoch":1}))
            .send()
            .await
            .unwrap();
        assert_eq!(state.status(), 200);
        assert_eq!(
            state.json::<serde_json::Value>().await.unwrap()["state"],
            if index == 0 { "leased" } else { "started" }
        );
        worker.0.kill().unwrap();
        worker.0.wait().unwrap();
        if let Some(proxy) = &proxy {
            proxy.release.send(()).unwrap();
        }
        drop(proxy);
        private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
        if index == 0 {
            let future = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
                + 31;
            sweep_service.sweep(future).unwrap();
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "not_sent");
            run_worker(&cli, &device, &grant, owner, &token, &journal);
        } else if index == 1 {
            run_worker(&cli, &device, &grant, owner, &token, &journal);
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "unknown");
        } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !root.path().join("node/effect-cancelled").exists() {
                assert!(std::time::Instant::now() < deadline, "provider cancellation not observed");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(!root.path().join("node/effect-returned").exists());
            let binding = serde_json::json!({"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","revision":1,"ownerPrincipal":"alice"});
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let response = client.post(format!("{owner}api/v1/node/hitl/bridge")).bearer_auth("synthetic-owner-token").json(&serde_json::json!({"binding":binding,"action":"status","kind":kind,"interactionId":card["id"],"operationId":op})).send().await.unwrap();
                let http_status = response.status().as_u16();
                let value: serde_json::Value = response.json().await.unwrap_or_default();
                let status = match value["status"].as_str() {
                    Some("pending") => "pending", Some("applying") => "applying",
                    Some("sentUnconfirmed") => "sentUnconfirmed", Some("acknowledged") => "acknowledged",
                    Some("withdrawn") => "withdrawn", Some("rejected") => "rejected",
                    Some("unknown") => "unknown", _ => "invalid",
                };
                if status == "unknown" { break; }
                assert!(std::time::Instant::now() < deadline, "owner receipt not observed: http={http_status}, status={status}");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            run_worker(&cli, &device, &grant, owner, &token, &journal);
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "unknown");
        }
        let count = client
            .get(format!("{owner}__fixture/effects"))
            .bearer_auth("synthetic-owner-token")
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap();
        assert_eq!(count["effects"], if index == 2 { 1 } else { 0 });
    }
    server.abort();
    let _ = server.await;
    drop(child);
    let db = root
        .path()
        .join("catalog/tenants")
        .join(tenant.as_str())
        .join("native-human-transit.sqlite3");
    assert!(db.is_file(), "actual Server transit DB must exist");
    assert!(!journal.join("hitl-claim-crash.json").exists());
    assert!(journal.join("hitl-lost-ack.json").is_file());
    assert!(journal.join("hitl-effect-crash.json").is_file());
    assert!(root.path().join("owner.stderr").is_file());
    assert!(root.path().join("owner-ready.stdout").is_file());
    for op in ["claim-crash", "lost-ack", "effect-crash"] {
        assert!(journal.join(format!("{op}-crash.stdout")).is_file());
        assert!(journal.join(format!("{op}-crash.stderr")).is_file());
    }
    fn digest(marker: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut child = Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(marker).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let digest = String::from_utf8(output.stdout).unwrap();
        hex::decode(digest.split_whitespace().next().unwrap()).unwrap()
    }
    let first = b"SYNTHETIC_EPHEMERAL_SECRET".as_slice();
    let second = b"SYNTHETIC_EPHEMERAL_OTHER".as_slice();
    let first_digest = digest(first);
    let second_digest = digest(second);
    let first_hex = hex::encode(&first_digest);
    let second_hex = hex::encode(&second_digest);
    let forbidden = [
        first,
        second,
        first_digest.as_slice(),
        second_digest.as_slice(),
        first_hex.as_bytes(),
        second_hex.as_bytes(),
    ];
    fn scan(dir: &std::path::Path, forbidden: &[&[u8]]) {
        for entry in std::fs::read_dir(dir).expect("inspect synthetic state directory") {
            let path = entry.expect("inspect synthetic state entry").path();
            let metadata =
                std::fs::symlink_metadata(&path).expect("inspect synthetic state metadata");
            assert!(
                !metadata.file_type().is_symlink(),
                "synthetic state must not contain symlinks"
            );
            if metadata.is_dir() {
                scan(&path, forbidden);
            } else {
                assert!(metadata.is_file(), "unexpected synthetic state file type");
                let bytes = std::fs::read(&path).expect("read every synthetic state file");
                for marker in forbidden {
                    assert!(
                        !bytes.windows(marker.len()).any(|w| w == *marker),
                        "sensitive marker persisted in synthetic state"
                    );
                }
            }
        }
    }
    scan(root.path(), &forbidden);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE and PHAROS_TEST_EPHEMERAL_CLI"]
async fn ephemeral_inflight_disconnect_records_cancellation_and_never_replays() {
    use std::{
        io::{BufRead, BufReader},
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        process::{Child, Command, Stdio},
    };
    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn private(path: &std::path::Path, value: &str) {
        std::fs::write(path, value).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn log_file(dir: &std::path::Path, name: &str) -> std::fs::File {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join(name))
            .expect("create private synthetic log")
    }
    static RUN_NUMBER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn run_worker(
        cli: &str,
        device: &std::path::Path,
        grant: &std::path::Path,
        base: &str,
        token: &std::path::Path,
        journal: &std::path::Path,
    ) {
        let number = RUN_NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut child = KillOnDrop(
            Command::new(cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(device)
                .arg("--grant-file")
                .arg(grant)
                .arg("--owner-base")
                .arg(base)
                .arg("--owner-token-file")
                .arg(token)
                .arg("--journal-dir")
                .arg(journal)
                .arg("--once")
                .stdout(Stdio::from(log_file(
                    journal,
                    &format!("worker-{number}.stdout"),
                )))
                .stderr(Stdio::from(log_file(
                    journal,
                    &format!("worker-{number}.stderr"),
                )))
                .spawn()
                .expect("launch synthetic worker"),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.0.try_wait().expect("wait for synthetic worker") {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.0.kill();
                let _ = child.0.wait();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        assert!(
            status.is_some_and(|s| s.success()),
            "synthetic worker failed or timed out"
        );
    }
    let example = std::env::var("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE")
        .expect("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE must name prebuilt synthetic Node fixture");
    let cli = std::env::var("PHAROS_TEST_EPHEMERAL_CLI")
        .expect("PHAROS_TEST_EPHEMERAL_CLI must name prebuilt synthetic CLI");
    enum FixtureRoot { Temporary(tempfile::TempDir), Preserved(std::path::PathBuf) }
    impl FixtureRoot {
        fn path(&self) -> &std::path::Path {
            match self { Self::Temporary(root) => root.path(), Self::Preserved(path) => path }
        }
    }
    let root = match std::env::var_os("PHAROS_TEST_NATIVE_CRASH_EVIDENCE_ROOT") {
        Some(value) => {
            use std::os::unix::fs::DirBuilderExt;
            let path = std::path::PathBuf::from(value);
            assert!(path.is_absolute(), "synthetic evidence directory must be absolute");
            std::fs::DirBuilder::new().mode(0o700).create(&path).expect("synthetic evidence directory must be new");
            eprintln!("synthetic crash evidence preserved at {}", path.display());
            FixtureRoot::Preserved(path)
        }
        None => FixtureRoot::Temporary(tempfile::tempdir().unwrap()),
    };
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    let access =
        TenantAccess::initialize(catalog, root.path().join("mapping.sqlite"), authority).unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    Directory::open(&rt).unwrap();
    drop(rt.native_human_queue_v2().unwrap());
    let lease =
        pharos_server::maintenance::NativeHumanExclusiveLease::acquire(root.path()).unwrap();
    let secret_service = Arc::new(
        pharos_server::native_human_queue::SecretTransitService::new(lease, 4, 65536).unwrap(),
    );
    let sweep_service = secret_service.clone();
    let ch = rt
        .collaboration()
        .unwrap()
        .create_channel(&actor("alice", "member-1"), "joint", "Synthetic")
        .unwrap()
        .channel_id;
    let nodes = NodeStore::initialize(root.path().join("nodes.sqlite")).unwrap();
    let (node, node_token) = enroll(&nodes, tenant.as_str(), "alice", "member-1", 42);
    Directory::open(&rt)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: node.clone(),
            session_ref: "shared".into(),
            owner: "alice".into(),
            membership: "member-1".into(),
            name: "synthetic".into(),
            provider: None,
            project: None,
            channels: vec![ch.clone()],
        })
        .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            pharos_server_http::native_human::router_with_ephemeral_service(
                bridge,
                nodes,
                ["https://fixture.test".to_string()].into_iter().collect(),
                Arc::new(pharos_server::native_human_read::Relay::default()),
                Some(secret_service),
            ),
        )
        .await
        .unwrap()
    });
    let server_root = format!("http://{addr}/");
    let base = format!("{}api/v1/tenants/{}", server_root, tenant.as_str());
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let grant = root.path().join("hitl-grant.json");
    let device = root.path().join("device.json");
    let token = root.path().join("owner-token");
    let journal = root.path().join("journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    private(&grant,&serde_json::json!({"grantId":"g1","revision":1,"enabled":true,"expiresAt":time+300,"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","sessionId":"fake-session-1","ownerPrincipal":"alice","capabilities":["hitl.read","hitl.answer","hitl.server_ephemeral_transit"]}).to_string());
    private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
    private(&token, "synthetic-owner-token");
    let mut child = KillOnDrop(
        Command::new(example)
            .arg(root.path().join("node"))
            .arg(&grant)
            .arg(&node)
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log_file(root.path(), "owner.stderr")))
            .spawn()
            .expect("launch synthetic Node"),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let ready_thread = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = ready_tx.send(result.map(|_| line));
    });
    let first = match ready_rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(line)) => line,
        _ => {
            let _ = child.0.kill();
            let _ = child.0.wait();
            let _ = ready_thread.join();
            panic!("synthetic Node readiness timed out or failed");
        }
    };
    ready_thread.join().unwrap();
    private(&root.path().join("owner-ready.stdout"), &first);
    let info: serde_json::Value =
        serde_json::from_str(&first).expect("synthetic Node did not publish readiness JSON");
    let owner = info["base"].as_str().unwrap();
    run_worker(&cli, &device, &grant, owner, &token, &journal);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let cards = info["cards"].as_array().unwrap();
    let questions: Vec<_> = cards
        .iter()
        .filter(|card| card["kind"] == "question")
        .collect();
    let approval = cards
        .iter()
        .find(|card| card["kind"] == "approval")
        .unwrap();
    assert_eq!(questions.len(), 2);
    let cases = [("effect-inflight", "question", questions[1])];
    for (_index, (op, kind, card)) in cases.into_iter().enumerate() {
        let index = 2;
        let scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":kind,"interactionId":card["id"],"revision":card["revision"],"fingerprint":card["fingerprint"]});
        let read = client
            .post(format!("{base}/human-board/native/read"))
            .header("cookie", "fixture=alice")
            .header("origin", "https://fixture.test")
            .json(&scope)
            .send()
            .await
            .unwrap();
        assert_eq!(read.status(), 200);
        let read_id = read.json::<serde_json::Value>().await.unwrap()["requestId"]
            .as_str()
            .unwrap()
            .to_owned();
        run_worker(&cli, &device, &grant, owner, &token, &journal);
        let viewed = client
            .get(format!("{base}/human-board/native/read/{read_id}"))
            .header("cookie", "fixture=alice")
            .send()
            .await
            .unwrap();
        assert_eq!(viewed.status(), 200);
        let answers = serde_json::json!([{"questionId":"secret","selected":[],"text":"SYNTHETIC_EPHEMERAL_SECRET"},{"questionId":"other","selected":[],"text":"SYNTHETIC_EPHEMERAL_OTHER"}]);
        let answer = if kind == "question" {
            serde_json::json!({"outcome":"answered","answers":answers})
        } else {
            serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":answers})
        };
        let mut command = scope.clone();
        command["operationId"] = op.into();
        command["readRequestId"] = read_id.into();
        command["expiresAt"] = serde_json::json!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 25
        );
        command["transitMode"] = "ephemeral".into();
        command["answer"] = answer;
        assert_eq!(
            client
                .post(format!("{base}/human-board/native/answers"))
                .header("cookie", "fixture=alice")
                .header("origin", "https://fixture.test")
                .json(&command)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        let proxy = if index < 2 {
            let target = if index == 0 {
                format!("/api/v1/tenants/{}/nodes/me/hitl/claim", tenant.as_str())
            } else {
                format!(
                    "/api/v1/tenants/{}/nodes/me/hitl/{op}/start",
                    tenant.as_str()
                )
            };
            Some(crash_proxy::HeldResponseProxy::start(addr, target).unwrap())
        } else {
            None
        };
        let endpoint = proxy
            .as_ref()
            .map(|p| p.base.as_str())
            .unwrap_or(&server_root);
        private(&device,&serde_json::json!({"base":endpoint,"origin":endpoint,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
        let mut worker = KillOnDrop(
            Command::new(&cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(&device)
                .arg("--grant-file")
                .arg(&grant)
                .arg("--owner-base")
                .arg(owner)
                .arg("--owner-token-file")
                .arg(&token)
                .arg("--journal-dir")
                .arg(&journal)
                .arg("--once")
                .stdin(Stdio::null())
                .stdout(Stdio::from(log_file(
                    &journal,
                    &format!("{op}-crash.stdout"),
                )))
                .stderr(Stdio::from(log_file(
                    &journal,
                    &format!("{op}-crash.stderr"),
                )))
                .spawn()
                .unwrap(),
        );
        if let Some(proxy) = &proxy {
            proxy
                .entered
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("upstream response was not reached");
        } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !root.path().join("node/effect-entered").exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "provider effect was not reached"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        let state = client
            .post(format!("{base}/nodes/me/hitl/{op}/status"))
            .bearer_auth(&node_token)
            .json(&serde_json::json!({"leaseEpoch":1}))
            .send()
            .await
            .unwrap();
        assert_eq!(state.status(), 200);
        assert_eq!(
            state.json::<serde_json::Value>().await.unwrap()["state"],
            if index == 0 { "leased" } else { "started" }
        );
        worker.0.kill().unwrap();
        worker.0.wait().unwrap();
        if let Some(proxy) = &proxy {
            proxy.release.send(()).unwrap();
        }
        drop(proxy);
        private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
        if index == 0 {
            let future = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
                + 31;
            sweep_service.sweep(future).unwrap();
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "not_sent");
            run_worker(&cli, &device, &grant, owner, &token, &journal);
        } else if index == 1 {
            run_worker(&cli, &device, &grant, owner, &token, &journal);
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "unknown");
        } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !root.path().join("node/effect-cancelled").exists() {
                assert!(std::time::Instant::now() < deadline, "provider future cancellation not observed");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(!root.path().join("node/effect-returned").exists());
            let binding = serde_json::json!({"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","revision":1,"ownerPrincipal":"alice"});
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let response = client.post(format!("{owner}api/v1/node/hitl/bridge")).bearer_auth("synthetic-owner-token").json(&serde_json::json!({"binding":binding,"action":"status","kind":kind,"interactionId":card["id"],"operationId":op})).send().await.unwrap();
                assert_eq!(response.status(), 200);
                let status = response.json::<serde_json::Value>().await.unwrap();
                if status["status"] == "unknown" { break; }
                assert!(std::time::Instant::now() < deadline, "owner cancellation not reconciled");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            run_worker(&cli, &device, &grant, owner, &token, &journal);
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "unknown");
        }
        let count = client
            .get(format!("{owner}__fixture/effects"))
            .bearer_auth("synthetic-owner-token")
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap();
        assert_eq!(count["effects"], if index == 2 { 1 } else { 0 });
    }
    server.abort();
    let _ = server.await;
    drop(child);
    let db = root
        .path()
        .join("catalog/tenants")
        .join(tenant.as_str())
        .join("native-human-transit.sqlite3");
    assert!(db.is_file(), "actual Server transit DB must exist");
    assert!(journal.join("hitl-effect-inflight.json").is_file());
    assert!(root.path().join("node/effect-cancelled").is_file());
    assert!(root.path().join("owner.stderr").is_file());
    assert!(root.path().join("owner-ready.stdout").is_file());
    for op in ["effect-inflight"] {
        assert!(journal.join(format!("{op}-crash.stdout")).is_file());
        assert!(journal.join(format!("{op}-crash.stderr")).is_file());
    }
    fn digest(marker: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut child = Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(marker).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let digest = String::from_utf8(output.stdout).unwrap();
        hex::decode(digest.split_whitespace().next().unwrap()).unwrap()
    }
    let first = b"SYNTHETIC_EPHEMERAL_SECRET".as_slice();
    let second = b"SYNTHETIC_EPHEMERAL_OTHER".as_slice();
    let first_digest = digest(first);
    let second_digest = digest(second);
    let first_hex = hex::encode(&first_digest);
    let second_hex = hex::encode(&second_digest);
    let forbidden = [
        first,
        second,
        first_digest.as_slice(),
        second_digest.as_slice(),
        first_hex.as_bytes(),
        second_hex.as_bytes(),
    ];
    fn scan(dir: &std::path::Path, forbidden: &[&[u8]]) {
        for entry in std::fs::read_dir(dir).expect("inspect synthetic state directory") {
            let path = entry.expect("inspect synthetic state entry").path();
            let metadata =
                std::fs::symlink_metadata(&path).expect("inspect synthetic state metadata");
            assert!(
                !metadata.file_type().is_symlink(),
                "synthetic state must not contain symlinks"
            );
            if metadata.is_dir() {
                scan(&path, forbidden);
            } else {
                assert!(metadata.is_file(), "unexpected synthetic state file type");
                let bytes = std::fs::read(&path).expect("read every synthetic state file");
                for marker in forbidden {
                    assert!(
                        !bytes.windows(marker.len()).any(|w| w == *marker),
                        "sensitive marker persisted in synthetic state"
                    );
                }
            }
        }
    }
    scan(root.path(), &forbidden);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE and PHAROS_TEST_EPHEMERAL_CLI"]
async fn ephemeral_owner_receipt_lost_ack_never_replays() {
    use std::{
        io::{BufRead, BufReader},
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        process::{Child, Command, Stdio},
    };
    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn private(path: &std::path::Path, value: &str) {
        std::fs::write(path, value).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn log_file(dir: &std::path::Path, name: &str) -> std::fs::File {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join(name))
            .expect("create private synthetic log")
    }
    static RUN_NUMBER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn run_worker(
        cli: &str,
        device: &std::path::Path,
        grant: &std::path::Path,
        base: &str,
        token: &std::path::Path,
        journal: &std::path::Path,
    ) {
        let number = RUN_NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut child = KillOnDrop(
            Command::new(cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(device)
                .arg("--grant-file")
                .arg(grant)
                .arg("--owner-base")
                .arg(base)
                .arg("--owner-token-file")
                .arg(token)
                .arg("--journal-dir")
                .arg(journal)
                .arg("--once")
                .stdout(Stdio::from(log_file(
                    journal,
                    &format!("worker-{number}.stdout"),
                )))
                .stderr(Stdio::from(log_file(
                    journal,
                    &format!("worker-{number}.stderr"),
                )))
                .spawn()
                .expect("launch synthetic worker"),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.0.try_wait().expect("wait for synthetic worker") {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.0.kill();
                let _ = child.0.wait();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        assert!(
            status.is_some_and(|s| s.success()),
            "synthetic worker failed or timed out"
        );
    }
    let example = std::env::var("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE")
        .expect("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE must name prebuilt synthetic Node fixture");
    let cli = std::env::var("PHAROS_TEST_EPHEMERAL_CLI")
        .expect("PHAROS_TEST_EPHEMERAL_CLI must name prebuilt synthetic CLI");
    enum FixtureRoot { Temporary(tempfile::TempDir), Preserved(std::path::PathBuf) }
    impl FixtureRoot {
        fn path(&self) -> &std::path::Path {
            match self { Self::Temporary(root) => root.path(), Self::Preserved(path) => path }
        }
    }
    let root = match std::env::var_os("PHAROS_TEST_NATIVE_CRASH_EVIDENCE_ROOT") {
        Some(value) => {
            use std::os::unix::fs::DirBuilderExt;
            let path = std::path::PathBuf::from(value);
            assert!(path.is_absolute(), "synthetic evidence directory must be absolute");
            std::fs::DirBuilder::new().mode(0o700).create(&path).expect("synthetic evidence directory must be new");
            eprintln!("synthetic crash evidence preserved at {}", path.display());
            FixtureRoot::Preserved(path)
        }
        None => FixtureRoot::Temporary(tempfile::tempdir().unwrap()),
    };
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    let access =
        TenantAccess::initialize(catalog, root.path().join("mapping.sqlite"), authority).unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    Directory::open(&rt).unwrap();
    drop(rt.native_human_queue_v2().unwrap());
    let lease =
        pharos_server::maintenance::NativeHumanExclusiveLease::acquire(root.path()).unwrap();
    let secret_service = Arc::new(
        pharos_server::native_human_queue::SecretTransitService::new(lease, 4, 65536).unwrap(),
    );
    let sweep_service = secret_service.clone();
    let ch = rt
        .collaboration()
        .unwrap()
        .create_channel(&actor("alice", "member-1"), "joint", "Synthetic")
        .unwrap()
        .channel_id;
    let nodes = NodeStore::initialize(root.path().join("nodes.sqlite")).unwrap();
    let (node, node_token) = enroll(&nodes, tenant.as_str(), "alice", "member-1", 42);
    Directory::open(&rt)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: node.clone(),
            session_ref: "shared".into(),
            owner: "alice".into(),
            membership: "member-1".into(),
            name: "synthetic".into(),
            provider: None,
            project: None,
            channels: vec![ch.clone()],
        })
        .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            pharos_server_http::native_human::router_with_ephemeral_service(
                bridge,
                nodes,
                ["https://fixture.test".to_string()].into_iter().collect(),
                Arc::new(pharos_server::native_human_read::Relay::default()),
                Some(secret_service),
            ),
        )
        .await
        .unwrap()
    });
    let server_root = format!("http://{addr}/");
    let base = format!("{}api/v1/tenants/{}", server_root, tenant.as_str());
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let grant = root.path().join("hitl-grant.json");
    let device = root.path().join("device.json");
    let token = root.path().join("owner-token");
    let journal = root.path().join("journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    private(&grant,&serde_json::json!({"grantId":"g1","revision":1,"enabled":true,"expiresAt":time+300,"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","sessionId":"fake-session-1","ownerPrincipal":"alice","capabilities":["hitl.read","hitl.answer","hitl.server_ephemeral_transit"]}).to_string());
    private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
    private(&token, "synthetic-owner-token");
    let mut child = KillOnDrop(
        Command::new(example)
            .arg(root.path().join("node"))
            .arg(&grant)
            .arg(&node)
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log_file(root.path(), "owner.stderr")))
            .spawn()
            .expect("launch synthetic Node"),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let ready_thread = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = ready_tx.send(result.map(|_| line));
    });
    let first = match ready_rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(line)) => line,
        _ => {
            let _ = child.0.kill();
            let _ = child.0.wait();
            let _ = ready_thread.join();
            panic!("synthetic Node readiness timed out or failed");
        }
    };
    ready_thread.join().unwrap();
    private(&root.path().join("owner-ready.stdout"), &first);
    let info: serde_json::Value =
        serde_json::from_str(&first).expect("synthetic Node did not publish readiness JSON");
    let owner = info["base"].as_str().unwrap();
    run_worker(&cli, &device, &grant, owner, &token, &journal);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let cards = info["cards"].as_array().unwrap();
    let questions: Vec<_> = cards
        .iter()
        .filter(|card| card["kind"] == "question")
        .collect();
    let approval = cards
        .iter()
        .find(|card| card["kind"] == "approval")
        .unwrap();
    assert_eq!(questions.len(), 2);
    let cases = [("effect-crash", "question", questions[1])];
    for (_index, (op, kind, card)) in cases.into_iter().enumerate() {
        let index = 2;
        let scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":kind,"interactionId":card["id"],"revision":card["revision"],"fingerprint":card["fingerprint"]});
        let read = client
            .post(format!("{base}/human-board/native/read"))
            .header("cookie", "fixture=alice")
            .header("origin", "https://fixture.test")
            .json(&scope)
            .send()
            .await
            .unwrap();
        assert_eq!(read.status(), 200);
        let read_id = read.json::<serde_json::Value>().await.unwrap()["requestId"]
            .as_str()
            .unwrap()
            .to_owned();
        run_worker(&cli, &device, &grant, owner, &token, &journal);
        let viewed = client
            .get(format!("{base}/human-board/native/read/{read_id}"))
            .header("cookie", "fixture=alice")
            .send()
            .await
            .unwrap();
        assert_eq!(viewed.status(), 200);
        let answers = serde_json::json!([{"questionId":"secret","selected":[],"text":"SYNTHETIC_EPHEMERAL_SECRET"},{"questionId":"other","selected":[],"text":"SYNTHETIC_EPHEMERAL_OTHER"}]);
        let answer = if kind == "question" {
            serde_json::json!({"outcome":"answered","answers":answers})
        } else {
            serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":answers})
        };
        let mut command = scope.clone();
        command["operationId"] = op.into();
        command["readRequestId"] = read_id.into();
        command["expiresAt"] = serde_json::json!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 25
        );
        command["transitMode"] = "ephemeral".into();
        command["answer"] = answer;
        assert_eq!(
            client
                .post(format!("{base}/human-board/native/answers"))
                .header("cookie", "fixture=alice")
                .header("origin", "https://fixture.test")
                .json(&command)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        let proxy = if index < 2 {
            let target = if index == 0 {
                format!("/api/v1/tenants/{}/nodes/me/hitl/claim", tenant.as_str())
            } else {
                format!(
                    "/api/v1/tenants/{}/nodes/me/hitl/{op}/start",
                    tenant.as_str()
                )
            };
            Some(crash_proxy::HeldResponseProxy::start(addr, target).unwrap())
        } else {
            None
        };
        let endpoint = proxy
            .as_ref()
            .map(|p| p.base.as_str())
            .unwrap_or(&server_root);
        private(&device,&serde_json::json!({"base":endpoint,"origin":endpoint,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
        let owner_addr = owner.strip_prefix("http://").unwrap().trim_end_matches('/').parse().unwrap();
        let owner_proxy = crash_proxy::HeldResponseProxy::start_answer(owner_addr, "/api/v1/node/hitl/bridge".into()).unwrap();
        let mut worker = KillOnDrop(
            Command::new(&cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(&device)
                .arg("--grant-file")
                .arg(&grant)
                .arg("--owner-base")
                .arg(&owner_proxy.base)
                .arg("--owner-token-file")
                .arg(&token)
                .arg("--journal-dir")
                .arg(&journal)
                .arg("--once")
                .stdin(Stdio::null())
                .stdout(Stdio::from(log_file(
                    &journal,
                    &format!("{op}-crash.stdout"),
                )))
                .stderr(Stdio::from(log_file(
                    &journal,
                    &format!("{op}-crash.stderr"),
                )))
                .spawn()
                .unwrap(),
        );
        if let Some(proxy) = &proxy {
            proxy
                .entered
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("upstream response was not reached");
        } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !root.path().join("node/effect-entered").exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "provider effect was not reached"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        std::fs::write(root.path().join("node/effect-release"), b"synthetic").unwrap();
        owner_proxy.entered.recv_timeout(std::time::Duration::from_secs(10)).expect("owner answer response was not reached");
        let binding = serde_json::json!({"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","revision":1,"ownerPrincipal":"alice"});
        let receipt = client.post(format!("{owner}api/v1/node/hitl/bridge")).bearer_auth("synthetic-owner-token").json(&serde_json::json!({"binding":binding,"action":"status","kind":kind,"interactionId":card["id"],"operationId":op})).send().await.unwrap();
        assert_eq!(receipt.status(), 200);
        assert_eq!(receipt.json::<serde_json::Value>().await.unwrap()["status"], "sentUnconfirmed");
        let count = client.get(format!("{owner}__fixture/effects")).bearer_auth("synthetic-owner-token").send().await.unwrap().json::<serde_json::Value>().await.unwrap();
        assert_eq!(count["effects"], 1);
        let state = client
            .post(format!("{base}/nodes/me/hitl/{op}/status"))
            .bearer_auth(&node_token)
            .json(&serde_json::json!({"leaseEpoch":1}))
            .send()
            .await
            .unwrap();
        assert_eq!(state.status(), 200);
        assert_eq!(
            state.json::<serde_json::Value>().await.unwrap()["state"],
            if index == 0 { "leased" } else { "started" }
        );
        worker.0.kill().unwrap();
        worker.0.wait().unwrap();
        owner_proxy.release.send(()).unwrap();
        drop(owner_proxy);
        if let Some(proxy) = &proxy {
            proxy.release.send(()).unwrap();
        }
        drop(proxy);
        private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
        if index == 0 {
            let future = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
                + 31;
            sweep_service.sweep(future).unwrap();
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "not_sent");
            run_worker(&cli, &device, &grant, owner, &token, &journal);
        } else if index == 1 {
            run_worker(&cli, &device, &grant, owner, &token, &journal);
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "unknown");
        } else {
            std::fs::write(root.path().join("node/effect-release"), b"synthetic").unwrap();
            let binding = serde_json::json!({"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","revision":1,"ownerPrincipal":"alice"});
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let response = client.post(format!("{owner}api/v1/node/hitl/bridge")).bearer_auth("synthetic-owner-token").json(&serde_json::json!({"binding":binding,"action":"status","kind":kind,"interactionId":card["id"],"operationId":op})).send().await.unwrap();
                let http_status = response.status().as_u16();
                let value: serde_json::Value = response.json().await.unwrap_or_default();
                let status = match value["status"].as_str() {
                    Some("pending") => "pending", Some("applying") => "applying",
                    Some("sentUnconfirmed") => "sentUnconfirmed", Some("acknowledged") => "acknowledged",
                    Some("withdrawn") => "withdrawn", Some("rejected") => "rejected",
                    Some("unknown") => "unknown", _ => "invalid",
                };
                if status == "sentUnconfirmed" { break; }
                assert!(std::time::Instant::now() < deadline, "owner receipt not observed: http={http_status}, status={status}");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            run_worker(&cli, &device, &grant, owner, &token, &journal);
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "sentUnconfirmed");
        }
        let count = client
            .get(format!("{owner}__fixture/effects"))
            .bearer_auth("synthetic-owner-token")
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap();
        assert_eq!(count["effects"], if index == 2 { 1 } else { 0 });
    }
    server.abort();
    let _ = server.await;
    drop(child);
    let db = root
        .path()
        .join("catalog/tenants")
        .join(tenant.as_str())
        .join("native-human-transit.sqlite3");
    assert!(db.is_file(), "actual Server transit DB must exist");
    assert!(journal.join("hitl-effect-crash.json").is_file());
    assert!(root.path().join("owner.stderr").is_file());
    assert!(root.path().join("owner-ready.stdout").is_file());
    for op in ["effect-crash"] {
        assert!(journal.join(format!("{op}-crash.stdout")).is_file());
        assert!(journal.join(format!("{op}-crash.stderr")).is_file());
    }
    fn digest(marker: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut child = Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(marker).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let digest = String::from_utf8(output.stdout).unwrap();
        hex::decode(digest.split_whitespace().next().unwrap()).unwrap()
    }
    let first = b"SYNTHETIC_EPHEMERAL_SECRET".as_slice();
    let second = b"SYNTHETIC_EPHEMERAL_OTHER".as_slice();
    let first_digest = digest(first);
    let second_digest = digest(second);
    let first_hex = hex::encode(&first_digest);
    let second_hex = hex::encode(&second_digest);
    let forbidden = [
        first,
        second,
        first_digest.as_slice(),
        second_digest.as_slice(),
        first_hex.as_bytes(),
        second_hex.as_bytes(),
    ];
    fn scan(dir: &std::path::Path, forbidden: &[&[u8]]) {
        for entry in std::fs::read_dir(dir).expect("inspect synthetic state directory") {
            let path = entry.expect("inspect synthetic state entry").path();
            let metadata =
                std::fs::symlink_metadata(&path).expect("inspect synthetic state metadata");
            assert!(
                !metadata.file_type().is_symlink(),
                "synthetic state must not contain symlinks"
            );
            if metadata.is_dir() {
                scan(&path, forbidden);
            } else {
                assert!(metadata.is_file(), "unexpected synthetic state file type");
                let bytes = std::fs::read(&path).expect("read every synthetic state file");
                for marker in forbidden {
                    assert!(
                        !bytes.windows(marker.len()).any(|w| w == *marker),
                        "sensitive marker persisted in synthetic state"
                    );
                }
            }
        }
    }
    scan(root.path(), &forbidden);
}


#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE and PHAROS_TEST_EPHEMERAL_CLI"]
async fn ephemeral_question_disconnect_persists_unknown_and_never_replays() {
    use std::{
        io::{BufRead, BufReader},
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        process::{Child, Command, Stdio},
    };
    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn private(path: &std::path::Path, value: &str) {
        std::fs::write(path, value).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn log_file(dir: &std::path::Path, name: &str) -> std::fs::File {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join(name))
            .expect("create private synthetic log")
    }
    static RUN_NUMBER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn run_worker(
        cli: &str,
        device: &std::path::Path,
        grant: &std::path::Path,
        base: &str,
        token: &std::path::Path,
        journal: &std::path::Path,
    ) {
        let number = RUN_NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut child = KillOnDrop(
            Command::new(cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(device)
                .arg("--grant-file")
                .arg(grant)
                .arg("--owner-base")
                .arg(base)
                .arg("--owner-token-file")
                .arg(token)
                .arg("--journal-dir")
                .arg(journal)
                .arg("--once")
                .stdout(Stdio::from(log_file(
                    journal,
                    &format!("worker-{number}.stdout"),
                )))
                .stderr(Stdio::from(log_file(
                    journal,
                    &format!("worker-{number}.stderr"),
                )))
                .spawn()
                .expect("launch synthetic worker"),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.0.try_wait().expect("wait for synthetic worker") {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.0.kill();
                let _ = child.0.wait();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        assert!(
            status.is_some_and(|s| s.success()),
            "synthetic worker failed or timed out"
        );
    }
    let example = std::env::var("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE")
        .expect("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE must name prebuilt synthetic Node fixture");
    let cli = std::env::var("PHAROS_TEST_EPHEMERAL_CLI")
        .expect("PHAROS_TEST_EPHEMERAL_CLI must name prebuilt synthetic CLI");
    enum FixtureRoot { Temporary(tempfile::TempDir), Preserved(std::path::PathBuf) }
    impl FixtureRoot {
        fn path(&self) -> &std::path::Path {
            match self { Self::Temporary(root) => root.path(), Self::Preserved(path) => path }
        }
    }
    let root = match std::env::var_os("PHAROS_TEST_NATIVE_CRASH_EVIDENCE_ROOT") {
        Some(value) => {
            use std::os::unix::fs::DirBuilderExt;
            let path = std::path::PathBuf::from(value);
            assert!(path.is_absolute(), "synthetic evidence directory must be absolute");
            std::fs::DirBuilder::new().mode(0o700).create(&path).expect("synthetic evidence directory must be new");
            eprintln!("synthetic crash evidence preserved at {}", path.display());
            FixtureRoot::Preserved(path)
        }
        None => FixtureRoot::Temporary(tempfile::tempdir().unwrap()),
    };
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    let access =
        TenantAccess::initialize(catalog, root.path().join("mapping.sqlite"), authority).unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    Directory::open(&rt).unwrap();
    drop(rt.native_human_queue_v2().unwrap());
    let lease =
        pharos_server::maintenance::NativeHumanExclusiveLease::acquire(root.path()).unwrap();
    let secret_service = Arc::new(
        pharos_server::native_human_queue::SecretTransitService::new(lease, 4, 65536).unwrap(),
    );
    let sweep_service = secret_service.clone();
    let ch = rt
        .collaboration()
        .unwrap()
        .create_channel(&actor("alice", "member-1"), "joint", "Synthetic")
        .unwrap()
        .channel_id;
    let nodes = NodeStore::initialize(root.path().join("nodes.sqlite")).unwrap();
    let (node, node_token) = enroll(&nodes, tenant.as_str(), "alice", "member-1", 42);
    Directory::open(&rt)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: node.clone(),
            session_ref: "shared".into(),
            owner: "alice".into(),
            membership: "member-1".into(),
            name: "synthetic".into(),
            provider: None,
            project: None,
            channels: vec![ch.clone()],
        })
        .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            pharos_server_http::native_human::router_with_ephemeral_service(
                bridge,
                nodes,
                ["https://fixture.test".to_string()].into_iter().collect(),
                Arc::new(pharos_server::native_human_read::Relay::default()),
                Some(secret_service),
            ),
        )
        .await
        .unwrap()
    });
    let server_root = format!("http://{addr}/");
    let base = format!("{}api/v1/tenants/{}", server_root, tenant.as_str());
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let grant = root.path().join("hitl-grant.json");
    let device = root.path().join("device.json");
    let token = root.path().join("owner-token");
    let journal = root.path().join("journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    private(&grant,&serde_json::json!({"grantId":"g1","revision":1,"enabled":true,"expiresAt":time+300,"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","sessionId":"fake-session-1","ownerPrincipal":"alice","capabilities":["hitl.read","hitl.answer","hitl.server_ephemeral_transit"]}).to_string());
    private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
    private(&token, "synthetic-owner-token");
    let mut child = KillOnDrop(
        Command::new(example)
            .arg(root.path().join("node"))
            .arg(&grant)
            .arg(&node)
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log_file(root.path(), "owner.stderr")))
            .spawn()
            .expect("launch synthetic Node"),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let ready_thread = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = ready_tx.send(result.map(|_| line));
    });
    let first = match ready_rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(line)) => line,
        _ => {
            let _ = child.0.kill();
            let _ = child.0.wait();
            let _ = ready_thread.join();
            panic!("synthetic Node readiness timed out or failed");
        }
    };
    ready_thread.join().unwrap();
    private(&root.path().join("owner-ready.stdout"), &first);
    let info: serde_json::Value =
        serde_json::from_str(&first).expect("synthetic Node did not publish readiness JSON");
    let owner = info["base"].as_str().unwrap();
    run_worker(&cli, &device, &grant, owner, &token, &journal);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let cards = info["cards"].as_array().unwrap();
    let questions: Vec<_> = cards
        .iter()
        .filter(|card| card["kind"] == "question")
        .collect();
    let approval = cards
        .iter()
        .find(|card| card["kind"] == "approval")
        .unwrap();
    assert_eq!(questions.len(), 2);
    let cases = [("effect-inflight", "question", questions[1])];
    for (_index, (op, kind, card)) in cases.into_iter().enumerate() {
        let index = 2;
        let scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":kind,"interactionId":card["id"],"revision":card["revision"],"fingerprint":card["fingerprint"]});
        let read = client
            .post(format!("{base}/human-board/native/read"))
            .header("cookie", "fixture=alice")
            .header("origin", "https://fixture.test")
            .json(&scope)
            .send()
            .await
            .unwrap();
        assert_eq!(read.status(), 200);
        let read_id = read.json::<serde_json::Value>().await.unwrap()["requestId"]
            .as_str()
            .unwrap()
            .to_owned();
        run_worker(&cli, &device, &grant, owner, &token, &journal);
        let viewed = client
            .get(format!("{base}/human-board/native/read/{read_id}"))
            .header("cookie", "fixture=alice")
            .send()
            .await
            .unwrap();
        assert_eq!(viewed.status(), 200);
        let answers = serde_json::json!([{"questionId":"secret","selected":[],"text":"SYNTHETIC_EPHEMERAL_SECRET"},{"questionId":"other","selected":[],"text":"SYNTHETIC_EPHEMERAL_OTHER"}]);
        let answer = if kind == "question" {
            serde_json::json!({"outcome":"answered","answers":answers})
        } else {
            serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":answers})
        };
        let mut command = scope.clone();
        command["operationId"] = op.into();
        command["readRequestId"] = read_id.into();
        command["expiresAt"] = serde_json::json!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 25
        );
        command["transitMode"] = "ephemeral".into();
        command["answer"] = answer;
        assert_eq!(
            client
                .post(format!("{base}/human-board/native/answers"))
                .header("cookie", "fixture=alice")
                .header("origin", "https://fixture.test")
                .json(&command)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        let proxy = if index < 2 {
            let target = if index == 0 {
                format!("/api/v1/tenants/{}/nodes/me/hitl/claim", tenant.as_str())
            } else {
                format!(
                    "/api/v1/tenants/{}/nodes/me/hitl/{op}/start",
                    tenant.as_str()
                )
            };
            Some(crash_proxy::HeldResponseProxy::start(addr, target).unwrap())
        } else {
            None
        };
        let endpoint = proxy
            .as_ref()
            .map(|p| p.base.as_str())
            .unwrap_or(&server_root);
        private(&device,&serde_json::json!({"base":endpoint,"origin":endpoint,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
        let mut worker = KillOnDrop(
            Command::new(&cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(&device)
                .arg("--grant-file")
                .arg(&grant)
                .arg("--owner-base")
                .arg(owner)
                .arg("--owner-token-file")
                .arg(&token)
                .arg("--journal-dir")
                .arg(&journal)
                .arg("--once")
                .stdin(Stdio::null())
                .stdout(Stdio::from(log_file(
                    &journal,
                    &format!("{op}-crash.stdout"),
                )))
                .stderr(Stdio::from(log_file(
                    &journal,
                    &format!("{op}-crash.stderr"),
                )))
                .spawn()
                .unwrap(),
        );
        if let Some(proxy) = &proxy {
            proxy
                .entered
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("upstream response was not reached");
        } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !root.path().join("node/effect-entered").exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "provider effect was not reached"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        let state = client
            .post(format!("{base}/nodes/me/hitl/{op}/status"))
            .bearer_auth(&node_token)
            .json(&serde_json::json!({"leaseEpoch":1}))
            .send()
            .await
            .unwrap();
        assert_eq!(state.status(), 200);
        assert_eq!(
            state.json::<serde_json::Value>().await.unwrap()["state"],
            if index == 0 { "leased" } else { "started" }
        );
        worker.0.kill().unwrap();
        worker.0.wait().unwrap();
        if let Some(proxy) = &proxy {
            proxy.release.send(()).unwrap();
        }
        drop(proxy);
        private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
        if index == 0 {
            let future = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
                + 31;
            sweep_service.sweep(future).unwrap();
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "not_sent");
            run_worker(&cli, &device, &grant, owner, &token, &journal);
        } else if index == 1 {
            run_worker(&cli, &device, &grant, owner, &token, &journal);
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "unknown");
        } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !root.path().join("node/effect-cancelled").exists() {
                assert!(std::time::Instant::now() < deadline, "provider future cancellation not observed");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(!root.path().join("node/effect-returned").exists());
            let binding = serde_json::json!({"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","revision":1,"ownerPrincipal":"alice"});
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let response = client.post(format!("{owner}api/v1/node/hitl/bridge")).bearer_auth("synthetic-owner-token").json(&serde_json::json!({"binding":binding,"action":"status","kind":kind,"interactionId":card["id"],"operationId":op})).send().await.unwrap();
                assert_eq!(response.status(), 200);
                let status = response.json::<serde_json::Value>().await.unwrap();
                if status["status"] == "unknown" { break; }
                assert_eq!(status["status"], "applying");
                assert!(std::time::Instant::now() < deadline, "online cancellation did not become unknown");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            let ledger = std::fs::read(root.path().join(if kind == "question" { "node/pending-questions.json" } else { "node/pending-approvals.json" })).unwrap();
            let ledger: serde_json::Value = serde_json::from_slice(&ledger).unwrap();
            let entries = ledger[if kind == "question" { "questions" } else { "approvals" }].as_object().unwrap();
            assert!(entries.values().any(|entry| entry["fence"]["operationId"] == op && entry["fence"]["delivery"] == "uncertain"), "same operation must durably record uncertain");
            run_worker(&cli, &device, &grant, owner, &token, &journal);
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "unknown");
        }
        let count = client
            .get(format!("{owner}__fixture/effects"))
            .bearer_auth("synthetic-owner-token")
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap();
        assert_eq!(count["effects"], if index == 2 { 1 } else { 0 });
    }
    server.abort();
    let _ = server.await;
    drop(child);
    let db = root
        .path()
        .join("catalog/tenants")
        .join(tenant.as_str())
        .join("native-human-transit.sqlite3");
    assert!(db.is_file(), "actual Server transit DB must exist");
    assert!(journal.join("hitl-effect-inflight.json").is_file());
    assert!(root.path().join("node/effect-cancelled").is_file());
    assert!(root.path().join("owner.stderr").is_file());
    assert!(root.path().join("owner-ready.stdout").is_file());
    for op in ["effect-inflight"] {
        assert!(journal.join(format!("{op}-crash.stdout")).is_file());
        assert!(journal.join(format!("{op}-crash.stderr")).is_file());
    }
    fn digest(marker: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut child = Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(marker).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let digest = String::from_utf8(output.stdout).unwrap();
        hex::decode(digest.split_whitespace().next().unwrap()).unwrap()
    }
    let first = b"SYNTHETIC_EPHEMERAL_SECRET".as_slice();
    let second = b"SYNTHETIC_EPHEMERAL_OTHER".as_slice();
    let first_digest = digest(first);
    let second_digest = digest(second);
    let first_hex = hex::encode(&first_digest);
    let second_hex = hex::encode(&second_digest);
    let forbidden = [
        first,
        second,
        first_digest.as_slice(),
        second_digest.as_slice(),
        first_hex.as_bytes(),
        second_hex.as_bytes(),
    ];
    fn scan(dir: &std::path::Path, forbidden: &[&[u8]]) {
        for entry in std::fs::read_dir(dir).expect("inspect synthetic state directory") {
            let path = entry.expect("inspect synthetic state entry").path();
            let metadata =
                std::fs::symlink_metadata(&path).expect("inspect synthetic state metadata");
            assert!(
                !metadata.file_type().is_symlink(),
                "synthetic state must not contain symlinks"
            );
            if metadata.is_dir() {
                scan(&path, forbidden);
            } else {
                assert!(metadata.is_file(), "unexpected synthetic state file type");
                let bytes = std::fs::read(&path).expect("read every synthetic state file");
                for marker in forbidden {
                    assert!(
                        !bytes.windows(marker.len()).any(|w| w == *marker),
                        "sensitive marker persisted in synthetic state"
                    );
                }
            }
        }
    }
    scan(root.path(), &forbidden);
}


#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE and PHAROS_TEST_EPHEMERAL_CLI"]
async fn ephemeral_approval_disconnect_persists_unknown_and_never_replays() {
    use std::{
        io::{BufRead, BufReader},
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        process::{Child, Command, Stdio},
    };
    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn private(path: &std::path::Path, value: &str) {
        std::fs::write(path, value).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn log_file(dir: &std::path::Path, name: &str) -> std::fs::File {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join(name))
            .expect("create private synthetic log")
    }
    static RUN_NUMBER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn run_worker(
        cli: &str,
        device: &std::path::Path,
        grant: &std::path::Path,
        base: &str,
        token: &std::path::Path,
        journal: &std::path::Path,
    ) {
        let number = RUN_NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut child = KillOnDrop(
            Command::new(cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(device)
                .arg("--grant-file")
                .arg(grant)
                .arg("--owner-base")
                .arg(base)
                .arg("--owner-token-file")
                .arg(token)
                .arg("--journal-dir")
                .arg(journal)
                .arg("--once")
                .stdout(Stdio::from(log_file(
                    journal,
                    &format!("worker-{number}.stdout"),
                )))
                .stderr(Stdio::from(log_file(
                    journal,
                    &format!("worker-{number}.stderr"),
                )))
                .spawn()
                .expect("launch synthetic worker"),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.0.try_wait().expect("wait for synthetic worker") {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.0.kill();
                let _ = child.0.wait();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        assert!(
            status.is_some_and(|s| s.success()),
            "synthetic worker failed or timed out"
        );
    }
    let example = std::env::var("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE")
        .expect("PHAROS_TEST_EPHEMERAL_NODE_EXAMPLE must name prebuilt synthetic Node fixture");
    let cli = std::env::var("PHAROS_TEST_EPHEMERAL_CLI")
        .expect("PHAROS_TEST_EPHEMERAL_CLI must name prebuilt synthetic CLI");
    enum FixtureRoot { Temporary(tempfile::TempDir), Preserved(std::path::PathBuf) }
    impl FixtureRoot {
        fn path(&self) -> &std::path::Path {
            match self { Self::Temporary(root) => root.path(), Self::Preserved(path) => path }
        }
    }
    let root = match std::env::var_os("PHAROS_TEST_NATIVE_CRASH_EVIDENCE_ROOT") {
        Some(value) => {
            use std::os::unix::fs::DirBuilderExt;
            let path = std::path::PathBuf::from(value);
            assert!(path.is_absolute(), "synthetic evidence directory must be absolute");
            std::fs::DirBuilder::new().mode(0o700).create(&path).expect("synthetic evidence directory must be new");
            eprintln!("synthetic crash evidence preserved at {}", path.display());
            FixtureRoot::Preserved(path)
        }
        None => FixtureRoot::Temporary(tempfile::tempdir().unwrap()),
    };
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let catalog = TenantCatalog::initialize(root.path().join("catalog")).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    let access =
        TenantAccess::initialize(catalog, root.path().join("mapping.sqlite"), authority).unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    Directory::open(&rt).unwrap();
    drop(rt.native_human_queue_v2().unwrap());
    let lease =
        pharos_server::maintenance::NativeHumanExclusiveLease::acquire(root.path()).unwrap();
    let secret_service = Arc::new(
        pharos_server::native_human_queue::SecretTransitService::new(lease, 4, 65536).unwrap(),
    );
    let sweep_service = secret_service.clone();
    let ch = rt
        .collaboration()
        .unwrap()
        .create_channel(&actor("alice", "member-1"), "joint", "Synthetic")
        .unwrap()
        .channel_id;
    let nodes = NodeStore::initialize(root.path().join("nodes.sqlite")).unwrap();
    let (node, node_token) = enroll(&nodes, tenant.as_str(), "alice", "member-1", 42);
    Directory::open(&rt)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: node.clone(),
            session_ref: "shared".into(),
            owner: "alice".into(),
            membership: "member-1".into(),
            name: "synthetic".into(),
            provider: None,
            project: None,
            channels: vec![ch.clone()],
        })
        .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            pharos_server_http::native_human::router_with_ephemeral_service(
                bridge,
                nodes,
                ["https://fixture.test".to_string()].into_iter().collect(),
                Arc::new(pharos_server::native_human_read::Relay::default()),
                Some(secret_service),
            ),
        )
        .await
        .unwrap()
    });
    let server_root = format!("http://{addr}/");
    let base = format!("{}api/v1/tenants/{}", server_root, tenant.as_str());
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let grant = root.path().join("hitl-grant.json");
    let device = root.path().join("device.json");
    let token = root.path().join("owner-token");
    let journal = root.path().join("journal");
    std::fs::create_dir(&journal).unwrap();
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o700)).unwrap();
    private(&grant,&serde_json::json!({"grantId":"g1","revision":1,"enabled":true,"expiresAt":time+300,"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","sessionId":"fake-session-1","ownerPrincipal":"alice","capabilities":["hitl.read","hitl.answer","hitl.server_ephemeral_transit"]}).to_string());
    private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
    private(&token, "synthetic-owner-token");
    let mut child = KillOnDrop(
        Command::new(example)
            .arg(root.path().join("node"))
            .arg(&grant)
            .arg(&node)
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log_file(root.path(), "owner.stderr")))
            .spawn()
            .expect("launch synthetic Node"),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let ready_thread = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = ready_tx.send(result.map(|_| line));
    });
    let first = match ready_rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok(line)) => line,
        _ => {
            let _ = child.0.kill();
            let _ = child.0.wait();
            let _ = ready_thread.join();
            panic!("synthetic Node readiness timed out or failed");
        }
    };
    ready_thread.join().unwrap();
    private(&root.path().join("owner-ready.stdout"), &first);
    let info: serde_json::Value =
        serde_json::from_str(&first).expect("synthetic Node did not publish readiness JSON");
    let owner = info["base"].as_str().unwrap();
    run_worker(&cli, &device, &grant, owner, &token, &journal);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let cards = info["cards"].as_array().unwrap();
    let questions: Vec<_> = cards
        .iter()
        .filter(|card| card["kind"] == "question")
        .collect();
    let approval = cards
        .iter()
        .find(|card| card["kind"] == "approval")
        .unwrap();
    assert_eq!(questions.len(), 2);
    let cases = [("effect-inflight", "approval", approval)];
    for (_index, (op, kind, card)) in cases.into_iter().enumerate() {
        let index = 2;
        let scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":kind,"interactionId":card["id"],"revision":card["revision"],"fingerprint":card["fingerprint"]});
        let read = client
            .post(format!("{base}/human-board/native/read"))
            .header("cookie", "fixture=alice")
            .header("origin", "https://fixture.test")
            .json(&scope)
            .send()
            .await
            .unwrap();
        assert_eq!(read.status(), 200);
        let read_id = read.json::<serde_json::Value>().await.unwrap()["requestId"]
            .as_str()
            .unwrap()
            .to_owned();
        run_worker(&cli, &device, &grant, owner, &token, &journal);
        let viewed = client
            .get(format!("{base}/human-board/native/read/{read_id}"))
            .header("cookie", "fixture=alice")
            .send()
            .await
            .unwrap();
        assert_eq!(viewed.status(), 200);
        let answers = serde_json::json!([{"questionId":"secret","selected":[],"text":"SYNTHETIC_EPHEMERAL_SECRET"},{"questionId":"other","selected":[],"text":"SYNTHETIC_EPHEMERAL_OTHER"}]);
        let answer = if kind == "question" {
            serde_json::json!({"outcome":"answered","answers":answers})
        } else {
            serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":answers})
        };
        let mut command = scope.clone();
        command["operationId"] = op.into();
        command["readRequestId"] = read_id.into();
        command["expiresAt"] = serde_json::json!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 25
        );
        command["transitMode"] = "ephemeral".into();
        command["answer"] = answer;
        assert_eq!(
            client
                .post(format!("{base}/human-board/native/answers"))
                .header("cookie", "fixture=alice")
                .header("origin", "https://fixture.test")
                .json(&command)
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        let proxy = if index < 2 {
            let target = if index == 0 {
                format!("/api/v1/tenants/{}/nodes/me/hitl/claim", tenant.as_str())
            } else {
                format!(
                    "/api/v1/tenants/{}/nodes/me/hitl/{op}/start",
                    tenant.as_str()
                )
            };
            Some(crash_proxy::HeldResponseProxy::start(addr, target).unwrap())
        } else {
            None
        };
        let endpoint = proxy
            .as_ref()
            .map(|p| p.base.as_str())
            .unwrap_or(&server_root);
        private(&device,&serde_json::json!({"base":endpoint,"origin":endpoint,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
        let mut worker = KillOnDrop(
            Command::new(&cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(&device)
                .arg("--grant-file")
                .arg(&grant)
                .arg("--owner-base")
                .arg(owner)
                .arg("--owner-token-file")
                .arg(&token)
                .arg("--journal-dir")
                .arg(&journal)
                .arg("--once")
                .stdin(Stdio::null())
                .stdout(Stdio::from(log_file(
                    &journal,
                    &format!("{op}-crash.stdout"),
                )))
                .stderr(Stdio::from(log_file(
                    &journal,
                    &format!("{op}-crash.stderr"),
                )))
                .spawn()
                .unwrap(),
        );
        if let Some(proxy) = &proxy {
            proxy
                .entered
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("upstream response was not reached");
        } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !root.path().join("node/effect-entered").exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "provider effect was not reached"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        let state = client
            .post(format!("{base}/nodes/me/hitl/{op}/status"))
            .bearer_auth(&node_token)
            .json(&serde_json::json!({"leaseEpoch":1}))
            .send()
            .await
            .unwrap();
        assert_eq!(state.status(), 200);
        assert_eq!(
            state.json::<serde_json::Value>().await.unwrap()["state"],
            if index == 0 { "leased" } else { "started" }
        );
        worker.0.kill().unwrap();
        worker.0.wait().unwrap();
        if let Some(proxy) = &proxy {
            proxy.release.send(()).unwrap();
        }
        drop(proxy);
        private(&device,&serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string());
        if index == 0 {
            let future = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
                + 31;
            sweep_service.sweep(future).unwrap();
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "not_sent");
            run_worker(&cli, &device, &grant, owner, &token, &journal);
        } else if index == 1 {
            run_worker(&cli, &device, &grant, owner, &token, &journal);
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "unknown");
        } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !root.path().join("node/effect-cancelled").exists() {
                assert!(std::time::Instant::now() < deadline, "provider future cancellation not observed");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(!root.path().join("node/effect-returned").exists());
            let binding = serde_json::json!({"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","revision":1,"ownerPrincipal":"alice"});
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let response = client.post(format!("{owner}api/v1/node/hitl/bridge")).bearer_auth("synthetic-owner-token").json(&serde_json::json!({"binding":binding,"action":"status","kind":kind,"interactionId":card["id"],"operationId":op})).send().await.unwrap();
                assert_eq!(response.status(), 200);
                let status = response.json::<serde_json::Value>().await.unwrap();
                if status["status"] == "unknown" { break; }
                assert_eq!(status["status"], "applying");
                assert!(std::time::Instant::now() < deadline, "online cancellation did not become unknown");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            let ledger = std::fs::read(root.path().join(if kind == "question" { "node/pending-questions.json" } else { "node/pending-approvals.json" })).unwrap();
            let ledger: serde_json::Value = serde_json::from_slice(&ledger).unwrap();
            let entries = ledger[if kind == "question" { "questions" } else { "approvals" }].as_object().unwrap();
            assert!(entries.values().any(|entry| entry["fence"]["operationId"] == op && entry["fence"]["delivery"] == "uncertain"), "same operation must durably record uncertain");
            run_worker(&cli, &device, &grant, owner, &token, &journal);
            let state = client
                .post(format!("{base}/nodes/me/hitl/{op}/status"))
                .bearer_auth(&node_token)
                .json(&serde_json::json!({"leaseEpoch":1}))
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap();
            assert_eq!(state["state"], "unknown");
        }
        let count = client
            .get(format!("{owner}__fixture/effects"))
            .bearer_auth("synthetic-owner-token")
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap();
        assert_eq!(count["effects"], if index == 2 { 1 } else { 0 });
    }
    server.abort();
    let _ = server.await;
    drop(child);
    let db = root
        .path()
        .join("catalog/tenants")
        .join(tenant.as_str())
        .join("native-human-transit.sqlite3");
    assert!(db.is_file(), "actual Server transit DB must exist");
    assert!(journal.join("hitl-effect-inflight.json").is_file());
    assert!(root.path().join("node/effect-cancelled").is_file());
    assert!(root.path().join("owner.stderr").is_file());
    assert!(root.path().join("owner-ready.stdout").is_file());
    for op in ["effect-inflight"] {
        assert!(journal.join(format!("{op}-crash.stdout")).is_file());
        assert!(journal.join(format!("{op}-crash.stderr")).is_file());
    }
    fn digest(marker: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut child = Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(marker).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let digest = String::from_utf8(output.stdout).unwrap();
        hex::decode(digest.split_whitespace().next().unwrap()).unwrap()
    }
    let first = b"SYNTHETIC_EPHEMERAL_SECRET".as_slice();
    let second = b"SYNTHETIC_EPHEMERAL_OTHER".as_slice();
    let first_digest = digest(first);
    let second_digest = digest(second);
    let first_hex = hex::encode(&first_digest);
    let second_hex = hex::encode(&second_digest);
    let forbidden = [
        first,
        second,
        first_digest.as_slice(),
        second_digest.as_slice(),
        first_hex.as_bytes(),
        second_hex.as_bytes(),
    ];
    fn scan(dir: &std::path::Path, forbidden: &[&[u8]]) {
        for entry in std::fs::read_dir(dir).expect("inspect synthetic state directory") {
            let path = entry.expect("inspect synthetic state entry").path();
            let metadata =
                std::fs::symlink_metadata(&path).expect("inspect synthetic state metadata");
            assert!(
                !metadata.file_type().is_symlink(),
                "synthetic state must not contain symlinks"
            );
            if metadata.is_dir() {
                scan(&path, forbidden);
            } else {
                assert!(metadata.is_file(), "unexpected synthetic state file type");
                let bytes = std::fs::read(&path).expect("read every synthetic state file");
                for marker in forbidden {
                    assert!(
                        !bytes.windows(marker.len()).any(|w| w == *marker),
                        "sensitive marker persisted in synthetic state"
                    );
                }
            }
        }
    }
    scan(root.path(), &forbidden);
}


#[path = "native_structured_owner_proxy.rs"]
mod native_structured_owner_proxy;
#[path = "native_structured_private_scan.rs"]
mod native_structured_private_scan;
fn diagnostic_node_route(path: &str) -> &'static str {
    if path.ends_with("/nodes/me/hitl/read/claim") { "node_read_claim" }
    else if path.contains("/nodes/me/hitl/read/") && path.ends_with("/response") { "node_read_response" }
    else if path.contains("/nodes/me/hitl-grants/") { "node_grant" }
    else if path.ends_with("/nodes/me/hitl-cards") { "node_cards" }
    else if path.ends_with("/nodes/me/hitl/claim") { "node_command_claim" }
    else if path.contains("/nodes/me/hitl/") { "node_command" }
    else { "other" }
}
// Only fixed labels and parsed numeric values may leave private worker logs.
fn safe_http_diagnostic(line: &str) -> Option<String> {
    let mut fields = line.split(' ');
    if fields.next()? != "fixture_http_failure" { return None; }
    let endpoint = match fields.next()? { "endpoint=owner" => "owner", "endpoint=server_read_claim" => "server_read_claim", "endpoint=server_read_response" => "server_read_response", "endpoint=server_command_claim" => "server_command_claim", "endpoint=server_other" => "server_other", _ => return None };
    let kind = fields.next()?;
    let detail = if let Some(value) = kind.strip_prefix("status=") {
        let status: u16 = value.parse().ok()?;
        if !(100..=599).contains(&status) { return None; }
        format!("status={status}")
    } else {
        let transport = match kind.strip_prefix("transport=")? {
            "InvalidUrl" | "UnknownScheme" | "Dns" | "InsecureRequestHttpsOnly" | "ConnectionFailed" | "TooManyRedirects" | "BadStatus" | "BadHeader" | "Io" | "InvalidProxyUrl" | "ProxyConnect" | "ProxyUnauthorized" | "HTTP" | "Other" => kind.strip_prefix("transport=")?,
            _ => return None,
        };
        let errno: i32 = fields.next()?.strip_prefix("errno=")?.parse().ok()?;
        format!("transport={transport} errno={errno}")
    };
    if fields.next().is_some() { return None; }
    Some(format!("fixture_http_failure endpoint={endpoint} {detail}"))
}
#[test]
fn http_diagnostic_rejects_untrusted_details() {
    assert!(safe_http_diagnostic("fixture_http_failure endpoint=owner transport=Io errno=0").is_some());
    assert!(safe_http_diagnostic("fixture_http_failure endpoint=server_command_claim status=503").is_some());
    assert!(safe_http_diagnostic("fixture_http_failure endpoint=owner status=503 secret").is_none());
    assert!(safe_http_diagnostic("fixture_http_failure endpoint=owner transport=secret errno=0").is_none());
}
#[test]
fn diagnostic_node_route_never_returns_input() {
    assert_eq!(diagnostic_node_route("/sensitive-token"), "other");
    assert_eq!(diagnostic_node_route("/tenant/secret/nodes/me/hitl/read/claim"), "node_read_claim");
}
// Append to server-http/tests/native_human.rs. Staged candidate: uncompiled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires pinned PHAROS_TEST_STRUCTURED_NODE_EXAMPLE, PHAROS_TEST_STRUCTURED_CLI, PHAROS_TEST_STRUCTURED_SOURCE_ROOT and PHAROS_TEST_STRUCTURED_EVIDENCE_PARENT"]
async fn native_structured_durable_typed_node_extended() {
    use std::{
        fs::{self, OpenOptions},
        io::{BufRead, BufReader, Read, Write},
        os::unix::{
            fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
            process::CommandExt,
        },
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };
    struct ServerTask(Option<tokio::task::JoinHandle<()>>);
    impl Drop for ServerTask {
        fn drop(&mut self) {
            if let Some(task) = &self.0 {
                task.abort();
            }
        }
    }
    impl ServerTask {
        async fn shutdown(mut self) {
            if let Some(task) = self.0.take() {
                task.abort();
                let _ = task.await;
            }
        }
    }
    struct Owned(Child);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    // pre_exec runs in the child; umask is async-signal-safe. Linux uses u32;
    // preserve the existing u16 declaration elsewhere (other ABIs are unverified).
    #[cfg(target_os = "linux")]
    type NativeMode = u32;
    #[cfg(not(target_os = "linux"))]
    type NativeMode = u16;
    unsafe extern "C" {
        fn umask(mask: NativeMode) -> NativeMode;
    }
    fn spawn_private(cmd: &mut Command) -> Owned {
        unsafe {
            cmd.pre_exec(|| {
                umask(0o077);
                Ok(())
            });
        }
        Owned(cmd.spawn().expect("spawn private child"))
    }
    fn audit_tree(path: &Path) -> std::io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        let mode = meta.permissions().mode() & 0o777;
        if meta.file_type().is_dir() {
            if mode != 0o700 {
                return Err(std::io::Error::other("private tree directory mode"));
            }
            for item in fs::read_dir(path)? {
                audit_tree(&item?.path())?;
            }
        } else if meta.file_type().is_file() {
            if mode != 0o600 {
                return Err(std::io::Error::other("private tree file mode"));
            }
        } else {
            return Err(std::io::Error::other("private tree entry type"));
        }
        Ok(())
    }
    fn wait(child: &mut Owned, seconds: u64) -> std::process::ExitStatus {
        let until = Instant::now() + Duration::from_secs(seconds);
        loop {
            if let Some(s) = child.0.try_wait().expect("wait child") {
                return s;
            }
            assert!(Instant::now() < until, "owned child deadline exceeded");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn private(path: &Path, bytes: &[u8]) {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .expect("private new");
        f.write_all(bytes).unwrap();
        f.sync_all().unwrap();
        assert_eq!(f.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    fn dir(path: &Path) {
        fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    fn digest(path: &Path) -> String {
        let mut child = spawn_private(
            Command::new("/usr/bin/shasum")
                .args(["-a", "256"])
                .arg(path)
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        );
        assert!(wait(&mut child, 15).success(), "digest failed");
        let mut out = String::new();
        child
            .0
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        let hash = out.split_whitespace().next().unwrap();
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|c| c.is_ascii_hexdigit()));
        hash.to_owned()
    }
    fn count_transit(db: &Path) -> u64 {
        let mut child = spawn_private(
            Command::new("/usr/bin/sqlite3")
                .arg("-readonly")
                .arg(db)
                .arg("SELECT count(*) FROM hitl_transit;")
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        );
        assert!(wait(&mut child, 15).success(), "queue inspection failed");
        let mut out = String::new();
        child
            .0
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        out.trim().parse().expect("invalid queue count")
    }
    fn spawn_worker(
        cli: &Path,
        device: &Path,
        grant: &Path,
        owner: &str,
        token: &Path,
        journal: &Path,
        log: &Path,
    ) -> Owned {
        let log = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(log)
            .unwrap();
        spawn_private(
            Command::new(cli)
                .arg("node-hitl-worker")
                .arg("--device-file")
                .arg(device)
                .arg("--grant-file")
                .arg(grant)
                .arg("--owner-base")
                .arg(owner)
                .arg("--owner-token-file")
                .arg(token)
                .arg("--journal-dir")
                .arg(journal)
                .arg("--once")
                .stdout(Stdio::null())
                .stderr(Stdio::from(log)),
        )
    }
    fn worker(
        cli: &Path,
        device: &Path,
        grant: &Path,
        owner: &str,
        token: &Path,
        journal: &Path,
        log: &Path,
    ) {
        fn category(line: &str) -> &'static str {
            match line {
                "node-hitl-worker: request failed or outcome uncertain" => "transport_uncertain",
                "node-hitl-worker: invalid response" | "node-hitl-worker: response too large" => "response",
                "node-hitl-worker: start uncertain" | "node-hitl-worker: expired command outcome unresolved" | "node-hitl-worker: start outcome unresolved; no redispatch" => "execution_uncertain",
                "node-hitl-worker: read card stale" | "node-hitl-worker: read scope rejected" | "node-hitl-worker: command scope rejected" | "node-hitl-worker: read card is not answerable" => "scope_or_card",
                "node-hitl-worker: worker locked" | "node-hitl-worker: lock unavailable" => "worker_lock",
                "node-hitl-worker: grant rejected" | "node-hitl-worker: grant changed before start" | "node-hitl-worker: grant changed before answer" => "grant",
                "node-hitl-worker: journal unavailable" | "node-hitl-worker: insecure journal" | "node-hitl-worker: journal write blocked" | "node-hitl-worker: journal sync" | "node-hitl-worker: journal rename" => "journal",
                "node-hitl-worker: invalid server" | "node-hitl-worker: invalid origin" | "node-hitl-worker: invalid owner" | "node-hitl-worker: invalid owner token" | "node-hitl-worker: invalid tenant" | "node-hitl-worker: insecure private file" => "configuration",
                _ => "unknown",
            }
        }
        assert_eq!(category("secret /private/path"), "unknown");
        let phase = match log.file_name().and_then(|s| s.to_str()) {
            Some("worker-init.log") => "initial_grant",
            Some("worker-read-true.log") => "read_true",
            Some("worker-read-none.log") => "read_none",
            Some("worker-read-false.log") => "read_false",
            Some("worker-read-local.log") => "read_local",
            Some("worker-read-server.log") => "read_server",
            Some("worker-answer-local.log") => "answer_local",
            Some("worker-answer-false.log") => "answer_false",
            Some("worker-answer-true.log") => "answer_true",
            Some("worker-answer-none.log") => "answer_none",
            Some("worker-answer-server.log") => "answer_server",
            Some("worker-repeat-false.log") => "answer_repeat",
            _ => "unknown",
        };
        eprintln!("fixture_worker_phase={phase}");
        let mut child = spawn_worker(cli, device, grant, owner, token, journal, log);
        let status = wait(&mut child, 45);
        let mut raw = String::new();
        let read_log = fs::File::open(log).and_then(|f| f.take(8192).read_to_string(&mut raw));
        for line in raw.lines().filter_map(safe_http_diagnostic) {
            eprintln!("{line}");
        }
        if !status.success() {
            let class = match read_log {
                Ok(_) => raw.lines().map(category).find(|c| *c != "unknown").unwrap_or("unknown"),
                Err(_) => "unknown",
            };
            panic!("worker failed: phase={phase}, exit={:?}, class={class}", status.code());
        }
    }
    native_structured_owner_proxy::assert_framing_controls();
    let example = PathBuf::from(
        std::env::var_os("PHAROS_TEST_STRUCTURED_NODE_EXAMPLE").expect("fixture binary"),
    );
    let cli = PathBuf::from(std::env::var_os("PHAROS_TEST_STRUCTURED_CLI").expect("worker binary"));
    let source =
        PathBuf::from(std::env::var_os("PHAROS_TEST_STRUCTURED_SOURCE_ROOT").expect("source root"));
    assert!(example.is_absolute() && cli.is_absolute() && source.is_absolute());
    let pinned = vec![
        std::env::current_exe().expect("test executable"),
        example.clone(),
        cli.clone(),
        PathBuf::from("/usr/bin/sqlite3"),
        PathBuf::from("/usr/bin/shasum"),
        source.join("rust/crates/pharos-http/examples/node_structured_bridge_fixture.rs"),
        source.join("rust/crates/pharos-http/src/node_hitl_grants.rs"),
        source.join("rust/crates/pharos-http/src/router.rs"),
        source.join("rust/crates/pharos-http/src/services/approval.rs"),
        source.join("rust/crates/pharos-server/src/native_human_read.rs"),
        source.join("rust/crates/pharos-server/src/native_human_queue.rs"),
        source.join("rust/crates/pharos-server-http/src/native_human.rs"),
        source.join("rust/crates/pharos-server-http/tests/native_human.rs"),
        source.join("rust/crates/pharos-server-http/tests/native_structured_owner_proxy.rs"),
        source.join("rust/crates/pharos-server-http/tests/native_structured_private_scan.rs"),
        source.join("rust/crates/pharos-cli/src/node_worker/hitl.rs"),
        source.join("rust/crates/pharos-api/src/lib.rs"),
        source.join("rust/crates/pharos-hitl/src/decision.rs"),
        source.join("rust/crates/pharos-http/src/services/session.rs"),
        source.join("rust/Cargo.toml"),
        source.join("rust/Cargo.lock"),
    ];
    let before: Vec<_> = pinned.iter().map(|p| digest(p)).collect();
    let evidence_parent = PathBuf::from(
        std::env::var_os("PHAROS_TEST_STRUCTURED_EVIDENCE_PARENT")
            .expect("private evidence parent"),
    );
    assert!(evidence_parent.is_absolute());
    let parent_metadata = fs::symlink_metadata(&evidence_parent).expect("private evidence parent");
    assert!(
        parent_metadata.file_type().is_dir()
            && parent_metadata.permissions().mode() & 0o777 == 0o700,
        "private evidence parent mode"
    );
    let root_dir = tempfile::Builder::new()
        .prefix("native-structured-positive-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(&evidence_parent)
        .unwrap();
    assert_eq!(
        fs::symlink_metadata(root_dir.path()).unwrap().permissions().mode() & 0o777,
        0o700,
        "fixture root mode"
    );
    let root = root_dir.keep();
    private(
        &root.join("pins-before.json"),
        serde_json::to_vec(
            &pinned
                .iter()
                .zip(&before)
                .map(|(p, h)| (p.display().to_string(), h))
                .collect::<Vec<_>>(),
        )
        .unwrap()
        .as_slice(),
    );
    let catalog = TenantCatalog::initialize(root.as_path().join("catalog")).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "member-1".into());
    let access =
        TenantAccess::initialize(catalog, root.as_path().join("mapping.sqlite"), authority)
            .unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    Directory::open(&rt).unwrap();
    let queue = rt.native_human_queue_v2().unwrap();
    let lease =
        pharos_server::maintenance::NativeHumanExclusiveLease::acquire(root.as_path()).unwrap();
    let service = Arc::new(
        pharos_server::native_human_queue::SecretTransitService::new(lease, 4, 65536).unwrap(),
    );
    let ch = rt
        .collaboration()
        .unwrap()
        .create_channel(&actor("alice", "member-1"), "joint", "Synthetic")
        .unwrap()
        .channel_id;
    let nodes = NodeStore::initialize(root.as_path().join("nodes.sqlite")).unwrap();
    let (node, node_token) = enroll(&nodes, tenant.as_str(), "alice", "member-1", 42);
    Directory::open(&rt)
        .unwrap()
        .upsert(&PublishedSession {
            node_id: node.clone(),
            session_ref: "shared".into(),
            owner: "alice".into(),
            membership: "member-1".into(),
            name: "synthetic".into(),
            provider: None,
            project: None,
            channels: vec![ch.clone()],
        })
        .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = ServerTask(Some(tokio::spawn(async move {
        axum::serve(
            listener,
            pharos_server_http::native_human::router_with_coordinator(
                bridge,
                nodes,
                ["https://fixture.test".to_string()].into_iter().collect(),
                Arc::new(pharos_server::native_human_read::Relay::default()),
                Some(service),
                false,
            ).layer(axum::middleware::from_fn(|request: axum::extract::Request, next: axum::middleware::Next| async move {
                let class=diagnostic_node_route(request.uri().path());
                let response=next.run(request).await;
                eprintln!("fixture_server_http endpoint={class} status={}", response.status().as_u16());
                response
            })),
        )
        .await
        .unwrap()
    })));
    let server_root = format!("http://{addr}/");
    let base = format!("{}api/v1/tenants/{}", server_root, tenant.as_str());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let grant = root.as_path().join("grant.json");
    let device = root.as_path().join("device.json");
    let token = root.as_path().join("owner-token");
    let journal = root.as_path().join("journal");
    let effects = root.as_path().join("effects.jsonl");
    dir(&journal);
    private(&grant, serde_json::json!({"grantId":"g1","revision":1,"enabled":true,"expiresAt":now+300,"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","sessionId":"fake-session-1","ownerPrincipal":"alice","capabilities":["hitl.read","hitl.answer","hitl.server_durable_transit"]}).to_string().as_bytes());
    private(&device, serde_json::json!({"base":server_root,"origin":server_root,"credential":node_token,"tenant":tenant.as_str(),"nodeId":node}).to_string().as_bytes());
    private(&token, b"synthetic-owner-token");
    let node_log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.as_path().join("node.stderr"))
        .unwrap();
    let mut child = spawn_private(
        Command::new(&example)
            .arg(root.as_path().join("node"))
            .arg(&grant)
            .arg(&node)
            .arg(&effects)
            .stdout(Stdio::piped())
            .stderr(Stdio::from(node_log)),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(result.map(|_| line));
    });
    let line = match rx.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok(line)) => line,
        _ => {
            let _ = child.0.kill();
            let _ = child.0.wait();
            let _ = reader.join();
            panic!("node readiness failed");
        }
    };
    reader.join().unwrap();
    let info: serde_json::Value = serde_json::from_str(&line).unwrap();
    let owner = info["base"].as_str().unwrap();
    let owner_address: std::net::SocketAddr = owner.strip_prefix("http://").and_then(|v| v.strip_suffix('/')).expect("loopback owner base").parse().expect("loopback owner address");
    assert!(owner_address.ip().is_loopback());
    let observed_owner = native_structured_owner_proxy::OwnerProxy::start_observed(owner_address).expect("owner diagnostic proxy");
    let binding = serde_json::json!({"grantId":"g1","revision":1,"tenant":tenant.as_str(),"channel":ch,"nodeId":node,"sessionRef":"shared","ownerPrincipal":"alice"});
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let mut cards = std::collections::BTreeMap::new();
    for card in info["cards"].as_array().unwrap() {
        let inspected = client.post(format!("{}api/v1/node/hitl/bridge", owner)).bearer_auth("synthetic-owner-token").json(&serde_json::json!({"binding":binding,"action":"inspect","kind":"approval","interactionId":card["id"]})).send().await.unwrap();
        assert_eq!(inspected.status(), 200);
        let inspected: serde_json::Value = inspected.json().await.unwrap();
        let actual = &inspected["card"]["card"];
        assert_eq!(actual["revision"], card["revision"]);
        assert_eq!(actual["fingerprint"], card["fingerprint"]);
        let question = &actual["kind"]["questions"][0];
        let label = question["question"]
            .as_str()
            .unwrap()
            .strip_prefix("Synthetic choice ")
            .unwrap();
        assert_eq!(question["isSecret"], label == "true");
        assert_eq!(question["allowsFreeText"], label == "true");
        cards.insert(label.to_string(), card.clone());
    }
    assert_eq!(cards.len(), 5);
    let marker = format!(
        "SYNTHETIC_SECRET_MARKER_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let controls_dir = tempfile::Builder::new()
        .prefix("native-structured-scan-controls-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(&evidence_parent)
        .unwrap();
    assert_eq!(
        fs::symlink_metadata(controls_dir.path()).unwrap().permissions().mode() & 0o777,
        0o700,
        "control root mode"
    );
    let controls = controls_dir.keep();
    // Independently known byte strings ensure a broken encoder cannot validate itself.
    let known = b"SYNTHETIC_SECRET_MARKER_CONTROL_2026";
    let known_encodings: [&[u8]; 3] = [
        known,
        b"53594e5448455449435f5345435245545f4d41524b45525f434f4e54524f4c5f32303236",
        b"U1lOVEhFVElDX1NFQ1JFVF9NQVJLRVJfQ09OVFJPTF8yMDI2",
    ];
    for (i, encoded) in known_encodings.iter().enumerate() {
        let control = controls.join(format!("known-{i}"));
        private(&control, encoded);
        assert_eq!(
            native_structured_private_scan::scan(&control, known).unwrap(),
            (1, 1)
        );
    }
    for (i, encoded) in native_structured_private_scan::patterns(marker.as_bytes())
        .unwrap()
        .iter()
        .enumerate()
    {
        let control = controls.join(format!("control-{i}"));
        private(&control, encoded);
        assert_eq!(
            native_structured_private_scan::scan(&control, marker.as_bytes()).unwrap(),
            (1, 1)
        );
    }
    // First worker publishes the actual local grant and opaque references through v2 HTTP.
    worker(
        &cli,
        &device,
        &grant,
        owner,
        &token,
        &journal,
        &root.as_path().join("worker-init.log"),
    );
    for label in ["true", "none", "false", "local", "server"] {
        let card = &cards[label];
        let scope = serde_json::json!({"channelId":ch,"nodeId":node,"sessionRef":"shared","grantId":"g1","grantRevision":1,"kind":"approval","interactionId":card["id"],"revision":card["revision"],"fingerprint":card["fingerprint"]});
        let response = client
            .post(format!("{base}/human-board/native/read"))
            .header("cookie", "fixture=alice")
            .header("origin", "https://fixture.test")
            .json(&scope)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let read = response.json::<serde_json::Value>().await.unwrap()["requestId"]
            .as_str()
            .unwrap()
            .to_owned();
        worker(
            &cli,
            &device,
            &grant,
            &observed_owner.base,
            &token,
            &journal,
            &root.as_path().join(format!("worker-read-{label}.log")),
        );
        let view = client
            .get(format!("{base}/human-board/native/read/{read}"))
            .header("cookie", "fixture=alice")
            .send()
            .await
            .unwrap();
        assert_eq!(view.status(), 200);
        let view: serde_json::Value = view.json().await.unwrap();
        assert_eq!(view["state"], "ready");
        assert_eq!(view["card"]["revision"], card["revision"]);
        assert_eq!(view["card"]["fingerprint"], card["fingerprint"]);
        assert_eq!(
            view["card"]["context"]["questions"][0]["isSecret"],
            label == "true"
        );
        let operation = format!("structured-{label}");
        let mut answer = scope.clone();
        answer["operationId"] = operation.clone().into();
        answer["readRequestId"] = read.into();
        answer["expiresAt"] = (now + 120).into();
        answer["transitMode"] = "serverDurable".into();
        answer["answer"] = serde_json::json!({"decision":"allowedOnce","questionnaireAnswers":[{"questionId":"q","selected":["Yes"]}]});
        if label == "true" {
            assert_eq!(
                view["card"]["context"]["questions"][0]["allowsFreeText"],
                true
            );
            answer["answer"]["questionnaireAnswers"][0]["selected"] = serde_json::json!([]);
            answer["answer"]["questionnaireAnswers"][0]["text"] = marker.clone().into();
        }
        if label == "none" {
            let mut invalid = answer.clone();
            invalid["operationId"] = "structured-invalid-choice".into();
            invalid["answer"]["questionnaireAnswers"][0]["selected"] =
                serde_json::json!(["Not-an-option"]);
            let denied = client
                .post(format!("{base}/human-board/native/answers"))
                .header("cookie", "fixture=alice")
                .header("origin", "https://fixture.test")
                .json(&invalid)
                .send()
                .await
                .unwrap();
            assert_eq!(denied.status(), 400);
            assert!(
                queue
                    .status(tenant.as_str(), &node, "structured-invalid-choice")
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                count_transit(
                    &root
                        .join("catalog")
                        .join("tenants")
                        .join(tenant.as_str())
                        .join("native-human-transit.sqlite3")
                ),
                0
            );
            assert_eq!(fs::metadata(&effects).unwrap().len(), 0);
        }
        if label == "server" {
            let revoked = client.put(format!("{base}/nodes/me/hitl-grants/g1")).bearer_auth(&node_token).json(&serde_json::json!({"revision":2,"channelId":ch,"sessionRef":"shared","expiresAt":now+300,"enabled":false,"allowedOperations":["hitl.read","hitl.answer","hitl.server_durable_transit"]})).send().await.unwrap();
            assert_eq!(revoked.status(), 200);
        }
        let queued = client
            .post(format!("{base}/human-board/native/answers"))
            .header("cookie", "fixture=alice")
            .header("origin", "https://fixture.test")
            .json(&answer)
            .send()
            .await
            .unwrap();
        if label == "true" {
            assert_eq!(queued.status(), 403);
            assert!(
                queue
                    .status(tenant.as_str(), &node, &operation)
                    .unwrap()
                    .is_none(),
                "secret operation unexpectedly persisted"
            );
            assert_eq!(
                count_transit(
                    &root
                        .join("catalog")
                        .join("tenants")
                        .join(tenant.as_str())
                        .join("native-human-transit.sqlite3")
                ),
                0
            );
            assert_eq!(fs::metadata(&effects).unwrap().len(), 0);
            let (files, matches) =
                native_structured_private_scan::scan(&root, marker.as_bytes()).unwrap();
            assert!(files > 0);
            assert_eq!(matches, 0);
            continue;
        }
        if label == "server" {
            assert_eq!(queued.status(), 403);
            assert!(
                queue
                    .status(tenant.as_str(), &node, &operation)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                count_transit(
                    &root
                        .join("catalog")
                        .join("tenants")
                        .join(tenant.as_str())
                        .join("native-human-transit.sqlite3")
                ),
                3
            );
            assert_eq!(fs::read_to_string(&effects).unwrap().lines().count(), 2);
            continue;
        }
        assert_eq!(queued.status(), 200);
        assert_eq!(
            queue
                .status(tenant.as_str(), &node, &operation)
                .unwrap()
                .unwrap()
                .0,
            "queued"
        );
        if label == "local" {
            let upstream: std::net::SocketAddr = owner
                .strip_prefix("http://")
                .unwrap()
                .trim_end_matches('/')
                .parse()
                .unwrap();
            let proxy = native_structured_owner_proxy::OwnerProxy::start_held_request(
                upstream,
                "/api/v1/node/hitl/bridge".into(),
            )
            .unwrap();
            let mut running = spawn_worker(
                &cli,
                &device,
                &grant,
                &proxy.base,
                &token,
                &journal,
                &root.join("worker-answer-local.log"),
            );
            proxy
                .entered
                .recv_timeout(Duration::from_secs(15))
                .expect("answer was not held");
            let original = fs::read(&grant).unwrap();
            let mut disabled: serde_json::Value = serde_json::from_slice(&original).unwrap();
            disabled["enabled"] = false.into();
            let replacement = root.join("grant-disabled.json");
            private(&replacement, disabled.to_string().as_bytes());
            fs::rename(&replacement, &grant).unwrap();
            proxy.release.send(()).unwrap();
            assert_eq!(
                proxy
                    .forwarded_status
                    .recv_timeout(Duration::from_secs(15))
                    .unwrap(),
                403
            );
            assert!(wait(&mut running, 45).success());
            let replacement = root.join("grant-restored.json");
            private(&replacement, &original);
            fs::rename(&replacement, &grant).unwrap();
            drop(proxy);
            assert_eq!(fs::read_to_string(&effects).unwrap().lines().count(), 2);
            assert_eq!(
                queue
                    .status(tenant.as_str(), &node, &operation)
                    .unwrap()
                    .unwrap()
                    .0,
                "unknown"
            );
            let reported = client
                .get(format!(
                    "{base}/human-board/native/answers/{operation}?channelId={ch}"
                ))
                .header("cookie", "fixture=alice")
                .send()
                .await
                .unwrap();
            assert_eq!(reported.status(), 200);
            assert_eq!(
                reported.json::<serde_json::Value>().await.unwrap()["state"],
                "unknown"
            );
            let journal_value: serde_json::Value = serde_json::from_slice(
                &fs::read(journal.join(format!("hitl-{operation}.json"))).unwrap(),
            )
            .unwrap();
            assert_eq!(journal_value["status"], "unknown");
            let status = client.post(format!("{}api/v1/node/hitl/bridge", owner)).bearer_auth("synthetic-owner-token").json(&serde_json::json!({"binding":binding,"action":"status","kind":"approval","interactionId":card["id"],"operationId":operation})).send().await.unwrap();
            assert_eq!(status.status(), 200);
            assert_eq!(
                status.json::<serde_json::Value>().await.unwrap()["status"],
                "unknown"
            );
            continue;
        } else if label == "false" {
            let upstream: std::net::SocketAddr = owner
                .strip_prefix("http://")
                .unwrap()
                .trim_end_matches('/')
                .parse()
                .unwrap();
            let proxy = native_structured_owner_proxy::OwnerProxy::start_drop_response(
                upstream,
                "/api/v1/node/hitl/bridge".into(),
            )
            .unwrap();
            worker(
                &cli,
                &device,
                &grant,
                &proxy.base,
                &token,
                &journal,
                &root.join("worker-answer-false.log"),
            );
            proxy
                .entered
                .recv_timeout(Duration::from_secs(15))
                .expect("answer response was not dropped");
            assert_eq!(
                proxy
                    .forwarded_status
                    .recv_timeout(Duration::from_secs(15))
                    .unwrap(),
                200
            );
            drop(proxy);
            // Repeat the exact owner action the worker sent, including its fence and operation.
            let replay = serde_json::json!({"binding":binding,"action":"answer","kind":"approval","interactionId":card["id"],"transitMode":"serverDurable","answer":{"approvalId":card["id"],"revision":card["revision"],"fingerprint":card["fingerprint"],"operationId":operation,"decision":"allowedOnce","questionnaireAnswers":[{"questionId":"q","selected":["Yes"]}]}});
            let retried = client
                .post(format!("{}api/v1/node/hitl/bridge", owner))
                .bearer_auth("synthetic-owner-token")
                .json(&replay)
                .send()
                .await
                .unwrap();
            assert_eq!(retried.status(), 200);
            assert_eq!(
                retried.json::<serde_json::Value>().await.unwrap()["status"],
                "acknowledged"
            );
            assert_eq!(fs::read_to_string(&effects).unwrap().lines().count(), 2);
            let mut changed = replay.clone();
            changed["answer"]["questionnaireAnswers"][0]["selected"] = serde_json::json!(["No"]);
            let conflict = client
                .post(format!("{}api/v1/node/hitl/bridge", owner))
                .bearer_auth("synthetic-owner-token")
                .json(&changed)
                .send()
                .await
                .unwrap();
            assert_eq!(conflict.status(), 409);
            assert_eq!(fs::read_to_string(&effects).unwrap().lines().count(), 2);
            worker(
                &cli,
                &device,
                &grant,
                owner,
                &token,
                &journal,
                &root.join("worker-repeat-false.log"),
            );
            assert_eq!(fs::read_to_string(&effects).unwrap().lines().count(), 2);
        } else {
            worker(
                &cli,
                &device,
                &grant,
                owner,
                &token,
                &journal,
                &root.join(format!("worker-answer-{label}.log")),
            );
        }
        let receipt = client
            .get(format!(
                "{base}/human-board/native/answers/{operation}?channelId={ch}"
            ))
            .header("cookie", "fixture=alice")
            .send()
            .await
            .unwrap();
        assert_eq!(receipt.status(), 200);
        assert_eq!(
            receipt.json::<serde_json::Value>().await.unwrap()["state"],
            "acknowledged"
        );
        assert_eq!(
            queue
                .status(tenant.as_str(), &node, &operation)
                .unwrap()
                .unwrap()
                .0,
            "acknowledged"
        );
        let canonical = client.post(format!("{}api/v1/node/hitl/bridge", owner)).bearer_auth("synthetic-owner-token").json(&serde_json::json!({"binding":binding,"action":"status","kind":"approval","interactionId":card["id"],"operationId":operation})).send().await.unwrap();
        assert_eq!(canonical.status(), 200);
        assert_eq!(
            canonical.json::<serde_json::Value>().await.unwrap()["status"],
            "acknowledged"
        );
        let journal_value: serde_json::Value = serde_json::from_slice(
            &fs::read(journal.join(format!("hitl-{operation}.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(journal_value["status"], "acknowledged");
        assert!(journal_value.get("command").is_none());
        let rows: Vec<serde_json::Value> = fs::read_to_string(&effects)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), if label == "none" { 1 } else { 2 });
        let row = rows.last().unwrap();
        assert_eq!(row["sessionId"], "fake-session-1");
        assert_eq!(row["approvalId"], format!("fixture-structured-{label}"));
        assert_eq!(row["decision"], "allowedOnce");
        assert_eq!(
            row["answers"],
            serde_json::json!([{"questionId":"q","selected":["Yes"]}])
        );
    }
    let after: Vec<_> = pinned.iter().map(|p| digest(p)).collect();
    private(
        &root.join("pins-after.json"),
        serde_json::to_vec(
            &pinned
                .iter()
                .zip(&after)
                .map(|(p, h)| (p.display().to_string(), h))
                .collect::<Vec<_>>(),
        )
        .unwrap()
        .as_slice(),
    );
    assert_eq!(before, after, "source or binary changed during run");
    server.shutdown().await;
    drop(child);
    // Never print entry names, file contents, tokens, or answer data on failure.
    assert!(
        audit_tree(&root).is_ok(),
        "fixture private tree audit failed"
    );
    assert!(
        audit_tree(&controls).is_ok(),
        "control private tree audit failed"
    );
}
