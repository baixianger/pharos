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
    node_stream::{node_stream_router, NodeStreamHub},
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
        Ok(ServerPrincipal { id: p.into() })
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
    let server = tokio::spawn(async move {
        let router = directory_router(bridge.clone(), nodes.clone(), directory_streams.clone(), ["http://localhost".to_owned()].into_iter().collect())
            .merge(channel_stream_router(bridge.clone(), ["http://localhost".to_owned()].into_iter().collect()))
            .merge(node_stream_router(bridge, nodes, directory_streams, ["http://localhost".to_owned()].into_iter().collect()));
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
    assert_eq!(send("bearer").bearer_auth("fixture-alice").send().await.unwrap().status(), 200);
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
    nodes_for_revoke
        .revoke(ta.as_str(), "alice", &node)
        .unwrap();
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
