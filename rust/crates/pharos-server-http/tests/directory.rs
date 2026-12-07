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
    tenant_directory::Directory,
};
use pharos_server_http::{
    directory::directory_router,
    channel_stream::channel_stream_router,
    node_stream::{node_stream_router_with_operations, owner_operation_store::{OwnerOperationStore, OperationIdentity}, NodeStreamHub},
    connection_hub::MemoryConnectionHub,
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
struct Authority(Arc<Mutex<HashMap<(String, String), String>>>);
impl MembershipAuthority for Authority {
    type Error = ();
    async fn membership_id(&self, p: &str, o: &str) -> Result<Option<String>, ()> {
        Ok(self.0.lock().unwrap().get(&(p.into(), o.into())).cloned())
    }
    async fn is_member(&self, p: &str, o: &str) -> Result<bool, ()> {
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
            .get(header::COOKIE).or_else(|| h.get(header::AUTHORIZATION))
            .and_then(|x| x.to_str().ok())
            .ok_or(ReadError::Unauthenticated)?;
        let p = cookie
            .strip_prefix("fixture=").or_else(|| cookie.strip_prefix("Bearer fixture-"))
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
#[tokio::test]
async fn directory_enforces_live_tenant_node_and_channel_scope() {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("pharos-directory-http-{}-{n}", std::process::id()));
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let authority = Authority::default();
    for (p, o, m) in [
        ("alice", "org-a", "alice-1"),
        ("bob", "org-a", "bob-1"),
        ("carol", "org-b", "carol-1"),
    ] {
        authority
            .0
            .lock()
            .unwrap()
            .insert((p.into(), o.into()), m.into());
    }
    let access =
        TenantAccess::initialize(catalog, root.join("mapping.sqlite"), authority.clone()).unwrap();
    let ta = access.provision("org-a").unwrap();
    let tb = access.provision("org-b").unwrap();
    let (_, ra) = access.resolve("alice", &ta).await.unwrap();
    let (_, rb) = access.resolve("carol", &tb).await.unwrap();
    // provision() already installs the directory schema before publishing ready;
    // reopen the live stores instead of re-initializing nonempty tenant DBs.
    Directory::open(&ra).unwrap();
    Directory::open(&rb).unwrap();
    let chat = ra.collaboration().unwrap();
    rb.collaboration().unwrap();
    let alice = actor("alice", "alice-1");
    let bob = actor("bob", "bob-1");
    let ch = chat
        .create_channel(&alice, "channel-key", "Shared")
        .unwrap()
        .channel_id;
    chat.set_member(&alice, &ch, &bob, "member", true).unwrap();
    let nodes = NodeStore::initialize(root.join("nodes.sqlite")).unwrap();
    let (node, token) = enroll(&nodes, ta.as_str(), "alice", "alice-1", 7);
    let (_, other_token) = enroll(&nodes, tb.as_str(), "carol", "carol-1", 8);
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let nodes_for_revoke = nodes.clone();
    let streams = NodeStreamHub::new();
    let directory_streams = streams.clone();
    let connections = Arc::new(MemoryConnectionHub::new());
    let router_connections = connections.clone();
    let owner_store = Arc::new(OwnerOperationStore::open(&root, Arc::new(pharos_server::maintenance::HostLease::acquire(&root).unwrap())).unwrap());
    let router_store = owner_store.clone();
    let server = tokio::spawn(async move {
        let router = directory_router(bridge.clone(), nodes.clone(), directory_streams.clone(), ["http://localhost".to_owned()].into_iter().collect())
            .merge(channel_stream_router(bridge.clone(), ["http://localhost".to_owned()].into_iter().collect()))
            .merge(node_stream_router_with_operations(bridge, nodes, directory_streams, router_connections, ["http://localhost".to_owned()].into_iter().collect(), Some(router_store)));
        axum::serve(listener, router)
            .await
            .unwrap()
    });
    let client = reqwest::Client::new();
    let base = format!("http://{addr}/api/v1/tenants/{}", ta.as_str());
    let get = |path: &str, user: &str| {
        client
            .get(format!("{base}{path}"))
            .header("cookie", format!("fixture={user}"))
    };
    assert_eq!(
        client
            .get(format!("{base}/nodes"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    // The owner can recover a submitted operation while its Node is offline;
    // reusing the key never dispatches, and a different original body conflicts.
    let op_url = format!("{base}/nodes/{node}/fs/list");
    let submit = |body: serde_json::Value| client.post(&op_url).header("cookie", "fixture=alice").header("origin", "http://localhost").header("idempotency-key", "saved-op").json(&body);
    let first = submit(serde_json::json!({"path":"/tmp"})).send().await.unwrap();
    assert_eq!(first.status(), 503);
    assert_eq!(first.json::<serde_json::Value>().await.unwrap()["status"], "failed");
    assert_eq!(submit(serde_json::json!({"path":"/tmp"})).send().await.unwrap().status(), 200);
    assert_eq!(submit(serde_json::json!({"path":"/other"})).send().await.unwrap().status(), 409);
    let op_status = format!("{base}/nodes/{node}/operations/saved-op");
    assert_eq!(client.get(&op_status).bearer_auth("fixture-bob").send().await.unwrap().status(), 404);
    assert_eq!(client.get(&op_status).bearer_auth("fixture-alice").send().await.unwrap().json::<serde_json::Value>().await.unwrap()["status"], "failed");
    let identity = OperationIdentity { tenant: ta.as_str().into(), node: node.clone(), principal: "alice".into(), membership_id: "alice-1".into(), idempotency_key: "saved-op".into() };
    assert!(owner_store.finish(&identity, "saved-op", &serde_json::json!({"type":"operationReceipt","operationId":"saved-op","ok":true,"result":{"entries":[]}})).is_err());
    // The same human can use a device token without an Origin. Cookie writes
    // require the configured Origin; Node/Agent and mixed credentials fail.
    assert_eq!(client.get(format!("{base}/nodes")).bearer_auth("fixture-alice").send().await.unwrap().status(), 200);
    assert_eq!(client.get(format!("{base}/nodes")).bearer_auth("fixture-alice").header("origin", "https://bad.invalid").send().await.unwrap().status(), 403);
    for credential in ["phn1_node", "pha1_agent", "invalid"] {
        assert_eq!(client.get(format!("{base}/nodes")).bearer_auth(credential).send().await.unwrap().status(), 401);
    }
    assert_eq!(client.get(format!("{base}/nodes")).bearer_auth("fixture-alice").header("cookie", "fixture=alice").send().await.unwrap().status(), 401);
    let messages = format!("{base}/channels/{ch}/messages");
    let send = |key: &str| client.post(&messages).header("idempotency-key", key).json(&serde_json::json!({"body":"hello","replyToMessageId":null}));
    let sent = send("bearer").bearer_auth("fixture-alice").send().await.unwrap();
    assert_eq!(sent.status(), 200);
    let sent: serde_json::Value = sent.json().await.unwrap();
    let sent_at = sent["createdAtMs"].as_i64().expect("message timestamp");
    let listed: serde_json::Value = client.get(&messages).bearer_auth("fixture-alice").send().await.unwrap().json().await.unwrap();
    let same = listed["messages"].as_array().unwrap().iter().find(|m| m["id"] == sent["id"]).unwrap();
    assert_eq!(same["createdAtMs"], sent_at);
    let receipt: serde_json::Value = client.get(format!("{messages}/requests/bearer")).bearer_auth("fixture-alice").send().await.unwrap().json().await.unwrap();
    assert_eq!(receipt["id"], sent["id"]);
    assert_eq!(receipt["createdAtMs"], sent_at);
    assert_eq!(send("cookie").header("cookie", "fixture=alice").header("origin", "http://localhost").send().await.unwrap().status(), 200);
    assert_eq!(send("no-origin").header("cookie", "fixture=alice").send().await.unwrap().status(), 403);
    assert_eq!(send("bad-origin").bearer_auth("fixture-alice").header("origin", "https://bad.invalid").send().await.unwrap().status(), 403);
    assert_eq!(get("/nodes", "carol").send().await.unwrap().status(), 403);
    let empty = get("/nodes", "alice")
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    assert_eq!(empty["nodes"][0]["presence"], "unknown");
    let stream_seen = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    streams.mark_online(ta.as_str(), &node);
    streams.upsert_machine_usage(ta.as_str(), &node, stream_seen * 1000, serde_json::from_value(serde_json::json!({
        "machineId":"local", "displayName":"Mac Pro", "reachable":true,
        "updatedAt":"2026-11-30T00:00:00Z"
    })).unwrap()).unwrap();
    let live: serde_json::Value = get("/nodes", "alice").send().await.unwrap().json().await.unwrap();
    assert_eq!(live["nodes"][0]["presence"], "recent");
    assert_eq!(live["nodes"][0]["displayName"], "Mac Pro");
    assert!(live["nodes"][0]["lastSeenAt"].as_i64().unwrap() >= stream_seen);
    streams.mark_offline(ta.as_str(), &node);
    let disconnected: serde_json::Value = get("/nodes", "alice").send().await.unwrap().json().await.unwrap();
    assert_eq!(disconnected["nodes"][0]["presence"], "stale");
    assert_eq!(disconnected["nodes"][0]["lastSeenAt"], live["nodes"][0]["lastSeenAt"]);

    // Exercise the real WebSocket transport: a Node receipt is persisted before
    // its acknowledgement, and the owner can replay the stored chunk.
    {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
        use pharos_protocol::node_stream::{NodeStreamClientFrame, NodeStreamServerFrame, NodeCapabilityPolicySummary, NodeCapability, NODE_STREAM_PROTOCOL_VERSION};
        let mut v1_req = format!("ws://{addr}/api/v1/tenants/{}/nodes/me/stream", ta.as_str()).into_client_request().unwrap();
        v1_req.headers_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
        let (mut v1, _) = tokio_tungstenite::connect_async(v1_req).await.unwrap();
        let _welcome = v1.next().await.unwrap().unwrap();
        let before_hello = client.post(&op_url).header("cookie","fixture=alice").header("origin","http://localhost").header("idempotency-key","pre-hello").json(&serde_json::json!({"path":"/tmp"})).send().await.unwrap();
        assert_eq!(before_hello.status(), 503);
        let old_hello = NodeStreamClientFrame::Hello { protocol_version:1, node_id:node.clone(), policy_summary: NodeCapabilityPolicySummary { authorized_roots:vec!["/tmp".into()], enabled_capabilities:vec![NodeCapability::FsBrowse], enabled_agents:vec![], updated_at_ms:1 } };
        v1.send(Message::Text(serde_json::to_string(&old_hello).unwrap().into())).await.unwrap();
        let rejected = tokio::time::timeout(std::time::Duration::from_secs(3), v1.next()).await.unwrap().unwrap().unwrap();
        assert!(matches!(rejected, Message::Close(Some(ref frame)) if u16::from(frame.code)==1002));
        let mut req = format!("ws://{addr}/api/v1/tenants/{}/nodes/me/stream", ta.as_str()).into_client_request().unwrap();
        req.headers_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
        let (mut socket, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let _welcome = socket.next().await.unwrap().unwrap();
        let hello = NodeStreamClientFrame::Hello { protocol_version: NODE_STREAM_PROTOCOL_VERSION, node_id:node.clone(), policy_summary: NodeCapabilityPolicySummary { authorized_roots:vec!["/tmp".into()], enabled_capabilities:vec![NodeCapability::FsBrowse,NodeCapability::ShellExec], enabled_agents:vec![], updated_at_ms:1 } };
        socket.send(Message::Text(serde_json::to_string(&hello).unwrap().into())).await.unwrap();
        // Observe the policy mirror instead of guessing when Hello was applied.
        for _ in 0..100 {
            let response = client.get(format!("{base}/nodes/{node}/capabilities")).bearer_auth("fixture-alice").send().await.unwrap();
            if response.text().await.unwrap().contains("fs.browse") { break; }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        // Publish an actual Node report, then exercise the mounted owner HTTP
        // routes rather than reaching into the hub's implementation.
        let row = |id: &str, path: &str, updated: &str, archived: bool| serde_json::json!({
            "sessionId": id, "machineId": "local", "agentType": "codex",
            "workspacePath": path, "title": id, "status": "idle",
            "updatedAt": updated, "avatarSeed": id, "archived": archived
        });
        let report = NodeStreamClientFrame::MachineInventory {
            observed_at_ms: 123,
            inventory: serde_json::json!({"machineId":"local", "inventoryStale":false,
                "sessions":[
                    row("old-archive", "/work/project", "2025-01-01T00:00:00Z", true),
                    row("z-tie", "/work/project/sub", "2026-01-01T00:00:00Z", false),
                    row("a-tie", "/work/project", "2026-01-01T01:00:00+01:00", false),
                    row("sibling", "/work/project-other", "2026-02-01T00:00:00Z", false)
                ]}),
        };
        socket.send(Message::Text(serde_json::to_string(&report).unwrap().into())).await.unwrap();
        let ack = tokio::time::timeout(std::time::Duration::from_secs(3), socket.next()).await.unwrap().unwrap().unwrap().into_text().unwrap();
        assert!(matches!(serde_json::from_str::<NodeStreamServerFrame>(&ack).unwrap(), NodeStreamServerFrame::ReportAck { ref report_kind, accepted: true, .. } if report_kind == "machineInventory"));

        let inventory = format!("{base}/nodes/{node}/inventory");
        let page = client.get(&inventory).bearer_auth("fixture-alice").header("origin", "http://localhost")
            .query(&[("archived", "hide"), ("limit", "1"), ("workspacePath", "/work/project")])
            .send().await.unwrap();
        assert_eq!(page.status(), 200);
        let page: serde_json::Value = page.json().await.unwrap();
        assert_eq!(page["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(page["sessions"][0]["sessionId"], "a-tie");
        let cursor = page["nextCursor"].as_str().unwrap();
        let next = client.get(&inventory).bearer_auth("fixture-alice").header("origin", "http://localhost")
            .query(&[("archived", "hide"), ("limit", "1"), ("workspacePath", "/work/project"), ("cursor", cursor)])
            .send().await.unwrap().json::<serde_json::Value>().await.unwrap();
        assert_eq!(next["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(next["sessions"][0]["sessionId"], "z-tie");
        assert!(next["nextCursor"].is_null());
        assert_eq!(client.get(&inventory).bearer_auth("fixture-alice").header("origin", "http://localhost")
            .query(&[("archived", "include"), ("limit", "1"), ("workspacePath", "/work/project"), ("cursor", cursor)])
            .send().await.unwrap().status(), 409);
        let archived = client.get(&inventory).bearer_auth("fixture-alice").header("origin", "http://localhost")
            .query(&[("archived", "only"), ("limit", "10")]).send().await.unwrap()
            .json::<serde_json::Value>().await.unwrap();
        assert_eq!(archived["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(archived["sessions"][0]["sessionId"], "old-archive");
        let detail = format!("{base}/nodes/{node}/sessions/old-archive");
        let detail_response = client.get(&detail).bearer_auth("fixture-alice").header("origin", "http://localhost").send().await.unwrap();
        assert_eq!(detail_response.status(), 200);
        let detail_body: serde_json::Value = detail_response.json().await.unwrap();
        assert_eq!(detail_body["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(detail_body["sessions"][0]["sessionId"], "old-archive");
        assert_eq!(client.get(&detail).bearer_auth("fixture-bob").header("origin", "http://localhost").send().await.unwrap().status(), 403);
        let cross_tenant = format!("http://{addr}/api/v1/tenants/{}/nodes/{node}/sessions/old-archive", tb.as_str());
        assert_eq!(client.get(cross_tenant).bearer_auth("fixture-carol").header("origin", "http://localhost").send().await.unwrap().status(), 404);
        // An obsolete Node must not replace the active v2 connection.
        let mut obsolete_req = format!("ws://{addr}/api/v1/tenants/{}/nodes/me/stream", ta.as_str()).into_client_request().unwrap();
        obsolete_req.headers_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
        let (mut obsolete, _) = tokio_tungstenite::connect_async(obsolete_req).await.unwrap();
        let _ = obsolete.next().await.unwrap().unwrap();
        obsolete.send(Message::Text(serde_json::to_string(&old_hello).unwrap().into())).await.unwrap();
        assert!(matches!(tokio::time::timeout(std::time::Duration::from_secs(3), obsolete.next()).await.unwrap().unwrap().unwrap(), Message::Close(Some(ref frame)) if u16::from(frame.code)==1002));
        let response = client.post(format!("{base}/nodes/{node}/shell")).header("cookie","fixture=alice").header("origin","http://localhost").header("idempotency-key","ws-op").json(&serde_json::json!({"cwd":"/tmp","command":"printf","args":["observedmissing"]})).send().await.unwrap();
        assert_eq!(response.status(), 202);
        assert_eq!(response.json::<serde_json::Value>().await.unwrap()["status"], "pending");
        let frame = tokio::time::timeout(std::time::Duration::from_secs(3), socket.next()).await.unwrap().unwrap().unwrap().into_text().unwrap();
        let dispatch: NodeStreamServerFrame = serde_json::from_str(&frame).unwrap();
        let wire_id = match dispatch { NodeStreamServerFrame::Dispatch { operation_id, idempotency_key, .. } => { assert_eq!(idempotency_key,"ws-op"); operation_id }, _ => panic!("expected dispatch") };
        let i = OperationIdentity { idempotency_key:"ws-op".into(), ..identity.clone() };
        assert!(owner_store.unknown(&i, "ws-op").unwrap());
        let interim = client.get(format!("{base}/nodes/{node}/operations/ws-op")).bearer_auth("fixture-alice").send().await.unwrap().json::<serde_json::Value>().await.unwrap();
        assert_eq!(interim["status"], "outcomeUnknown");
        let chunk = NodeStreamClientFrame::StreamChunk { operation_id:wire_id.clone(), seq:0, stream:"stdout".into(), data:"observed".into() };
        socket.send(Message::Text(serde_json::to_string(&chunk).unwrap().into())).await.unwrap();
        for seq in 1..1030 {
            let progress = NodeStreamClientFrame::StreamChunk { operation_id:wire_id.clone(), seq, stream:"stdout".into(), data:"x".into() };
            socket.send(Message::Text(serde_json::to_string(&progress).unwrap().into())).await.unwrap();
        }
        let receipt = NodeStreamClientFrame::OperationReceipt { operation_id:wire_id.clone(), ok:true, result:Some(serde_json::json!({"stdout":format!("observed{}missing", "x".repeat(1029)),"stderr":"","exitCode":0})), error_code:None, error_message:None };
        socket.send(Message::Text(serde_json::to_string(&receipt).unwrap().into())).await.unwrap();
        let ack = tokio::time::timeout(std::time::Duration::from_secs(30), socket.next()).await.unwrap().unwrap().unwrap().into_text().unwrap();
        assert!(matches!(serde_json::from_str::<NodeStreamServerFrame>(&ack).unwrap(), NodeStreamServerFrame::OperationReceiptAck { operation_id, receipt:ref r } if operation_id==wire_id && r==&receipt));
        let status = client.get(format!("{base}/nodes/{node}/operations/ws-op")).bearer_auth("fixture-alice").send().await.unwrap().json::<serde_json::Value>().await.unwrap();
        assert_eq!(status["status"], "completed");
        assert_eq!(status["receipt"]["result"]["stdout"], format!("observed{}missing", "x".repeat(1029)));
        let mut watch_req = format!("ws://{addr}/api/v1/tenants/{}/nodes/{node}/operations/ws-op/stream?after=0", ta.as_str()).into_client_request().unwrap();
        watch_req.headers_mut().insert("authorization", "Bearer fixture-alice".parse().unwrap());
        let (mut watch, _) = tokio_tungstenite::connect_async(watch_req).await.unwrap();
        let mut seen = Vec::new();
        for _ in 0..4 {
            let item = tokio::time::timeout(std::time::Duration::from_secs(3), watch.next()).await.unwrap().unwrap().unwrap().into_text().unwrap();
            seen.push(serde_json::from_str::<serde_json::Value>(&item).unwrap());
        }
        assert!(seen.iter().any(|e| e["event"]["data"] == "observed"));
        assert!(!seen.iter().any(|e| e["event"]["data"] == "missing"));
        let mut cursor = 0;
        let mut all = Vec::new();
        loop {
            let page = owner_store.events(&i, "ws-op", cursor, 128).unwrap();
            if page.is_empty() { break; }
            cursor = page.last().unwrap().sequence;
            all.extend(page);
        }
        assert!(all.iter().any(|e| e.event["data"] == "observed"));
        assert!(all.iter().any(|e| e.event["eventsTruncated"] == true));
        assert!(all.iter().any(|e| e.event["status"] == "completed"));

        // A replaced connection cannot persist or acknowledge a late receipt.
        let response = client.post(&op_url).header("cookie","fixture=alice").header("origin","http://localhost").header("idempotency-key","generation-op").json(&serde_json::json!({"path":"/tmp"})).send().await.unwrap();
        assert_eq!(response.status(), 202);
        let dispatch: NodeStreamServerFrame = serde_json::from_str(&tokio::time::timeout(std::time::Duration::from_secs(3), socket.next()).await.unwrap().unwrap().unwrap().into_text().unwrap()).unwrap();
        let generation_wire = match dispatch { NodeStreamServerFrame::Dispatch { operation_id, .. } => operation_id, _ => panic!("expected dispatch") };
        let old_generation = connections.with_node_generation(ta.as_str(), &node, |g, _| g).unwrap();
        let mut replacement_req = format!("ws://{addr}/api/v1/tenants/{}/nodes/me/stream", ta.as_str()).into_client_request().unwrap();
        replacement_req.headers_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
        let (mut replacement, _) = tokio_tungstenite::connect_async(replacement_req).await.unwrap();
        let _welcome = replacement.next().await.unwrap().unwrap();
        replacement.send(Message::Text(serde_json::to_string(&hello).unwrap().into())).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if connections.with_node_generation(ta.as_str(), &node, |g, _| g).is_some_and(|g| g != old_generation) { break; }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        let late = NodeStreamClientFrame::OperationReceipt { operation_id:generation_wire.clone(), ok:true, result:Some(serde_json::json!({"entries":["late"]})), error_code:None, error_message:None };
        let _ = socket.send(Message::Text(serde_json::to_string(&late).unwrap().into())).await;
        let old_reply = tokio::time::timeout(std::time::Duration::from_millis(300), socket.next()).await;
        assert!(!matches!(old_reply, Ok(Some(Ok(Message::Text(ref text)))) if matches!(serde_json::from_str::<NodeStreamServerFrame>(text), Ok(NodeStreamServerFrame::OperationReceiptAck { .. }))));
        let generation_id = OperationIdentity { idempotency_key:"generation-op".into(), ..identity.clone() };
        assert_eq!(owner_store.get(&generation_id, "generation-op").unwrap().unwrap().status, "pending");
        let final_receipt = NodeStreamClientFrame::OperationReceipt { operation_id:generation_wire.clone(), ok:true, result:Some(serde_json::json!({"entries":["current"]})), error_code:None, error_message:None };
        for _ in 0..2 {
            replacement.send(Message::Text(serde_json::to_string(&final_receipt).unwrap().into())).await.unwrap();
            let ack = tokio::time::timeout(std::time::Duration::from_secs(3), replacement.next()).await.unwrap().unwrap().unwrap().into_text().unwrap();
            assert!(matches!(serde_json::from_str::<NodeStreamServerFrame>(&ack).unwrap(), NodeStreamServerFrame::OperationReceiptAck { operation_id, receipt:ref r } if operation_id==generation_wire && r==&final_receipt));
        }
        let events = owner_store.events(&generation_id, "generation-op", 0, 128).unwrap();
        assert_eq!(events.iter().filter(|e| e.event["status"] == "completed").count(), 1);
        assert_eq!(owner_store.get(&generation_id, "generation-op").unwrap().unwrap().receipt.unwrap()["result"]["entries"][0], "current");
        // Reopen the persisted database independently, not the in-memory store view.
        let reopened = rusqlite::Connection::open_with_flags(root.join("owner-operations/operations.sqlite"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let (stored_status, stored_receipt): (String, String) = reopened.query_row("SELECT status, receipt FROM operations WHERE tenant=?1 AND node=?2 AND principal=?3 AND membership_id=?4 AND operation_id=?5", rusqlite::params![ta.as_str(), node, "alice", "alice-1", "generation-op"], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
        assert_eq!(stored_status, "completed");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&stored_receipt).unwrap()["result"]["entries"][0], "current");
        replacement.send(Message::Text(serde_json::to_string(&hello).unwrap().into())).await.unwrap();
        assert!(matches!(tokio::time::timeout(std::time::Duration::from_secs(3), replacement.next()).await.unwrap(), None | Some(Ok(Message::Close(_)))));
    }

    let write = |path: &str| client.put(format!("{base}{path}")).bearer_auth(&token);
    assert_eq!(
        write("/nodes/me/presence")
            .header("cookie", "fixture=alice")
            .json(&serde_json::json!({"displayName":"Desk"}))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .put(format!("{base}/nodes/me/presence"))
            .bearer_auth(&other_token)
            .json(&serde_json::json!({"displayName":"Desk"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        write("/nodes/me/presence")
            .json(&serde_json::json!({"displayName":"Desk"}))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let value = serde_json::json!({"name":"Public title","providerType":null,"projectRef":null,"channelIds":[ch]});
    assert_eq!(
        write("/nodes/me/sessions/public-ref")
            .json(&value)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let private = serde_json::json!({"name":"Private title","providerType":null,"projectRef":null,"channelIds":[]});
    assert_eq!(
        write("/nodes/me/sessions/private-ref")
            .json(&private)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let invalid_project = serde_json::json!({"name":"Changed","providerType":null,"projectRef":"missing-project","channelIds":[]});
    assert_eq!(
        write("/nodes/me/sessions/public-ref")
            .json(&invalid_project)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let invalid_channel = serde_json::json!({"name":"Changed","providerType":null,"projectRef":null,"channelIds":["unknown-channel"]});
    assert_eq!(
        write("/nodes/me/sessions/public-ref")
            .json(&invalid_channel)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let mut forbidden_extra = value.clone();
    forbidden_extra["path"] = "/private/path".into();
    assert_eq!(
        write("/nodes/me/sessions/public-ref")
            .json(&forbidden_extra)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let response = get("/sessions", "bob").send().await.unwrap();
    assert_eq!(response.status(), 200);
    let body = response.text().await.unwrap();
    assert!(body.contains("Public title"));
    assert!(!body.contains("Private title"));
    assert!(!body.contains("/private/path"));
    assert!(!body.contains(&token));
    let bob_nodes = get("/nodes", "bob")
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    assert_eq!(bob_nodes["nodes"][0]["nodeId"], node);
    assert_eq!(bob_nodes["nodes"][0]["presence"], "stale");
    let public_status = format!("/nodes/{node}/sessions/public-ref/status");
    let private_status = format!("/nodes/{node}/sessions/private-ref/status");
    let capabilities = format!("/nodes/{node}/capabilities");
    for (path, status) in [(&public_status, 200), (&private_status, 404), (&capabilities, 200)] {
        assert_eq!(get(path, "bob").header("origin", "http://localhost").send().await.unwrap().status(), status);
    }
    chat.set_member(&alice, &ch, &bob, "member", false).unwrap();
    for path in [&public_status, &private_status, &capabilities] {
        assert_eq!(get(path, "bob").header("origin", "http://localhost").send().await.unwrap().status(), 404);
    }
    assert!(
        get("/sessions", "bob")
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap()["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        get("/nodes", "bob")
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap()["nodes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        client
            .delete(format!("{base}/nodes/me/sessions/public-ref"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(Directory::open(&ra).unwrap().sessions().unwrap().len(), 1);
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org-a".into()), "alice-2".into());
    assert_eq!(
        write("/nodes/me/presence")
            .json(&serde_json::json!({"displayName":"Old"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert!(
        get("/sessions", "alice")
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap()["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(get(&format!("/nodes/{node}/usage"), "alice").header("origin", "http://localhost").send().await.unwrap().status(), 403);
    assert_eq!(get(&private_status, "alice").header("origin", "http://localhost").send().await.unwrap().status(), 404);
    // Restore the original membership to isolate revocation from the
    // membership-generation denial checked immediately above.
    authority.0.lock().unwrap().insert(("alice".into(), "org-a".into()), "alice-1".into());
    assert_eq!(get(&format!("/nodes/{node}/sessions/old-archive"), "alice")
        .header("origin", "http://localhost").send().await.unwrap().status(), 200);
    nodes_for_revoke
        .revoke(ta.as_str(), "alice", &node)
        .unwrap();
    assert_eq!(get(&format!("/nodes/{node}/sessions/old-archive"), "alice")
        .header("origin", "http://localhost").send().await.unwrap().status(), 404);
    assert_eq!(
        write("/nodes/me/presence")
            .json(&serde_json::json!({"displayName":"Revoked"}))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    server.abort();
}
