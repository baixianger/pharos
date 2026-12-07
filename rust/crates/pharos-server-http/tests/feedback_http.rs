#![cfg(feature = "server-identity")]
//! Actual loopback HTTP against synthetic tenant identities and SQLite.
use async_trait::async_trait;
use axum::http::{HeaderMap, header};
use pharos_api::identity::ServerPrincipal;
use pharos_server::{
    TenantCatalog,
    collaboration::{ChatActor, ChatActorKind},
    tenant_access::{MembershipAuthority, TenantAccess},
};
use pharos_server_http::{
    feedback::{FeedbackConfig, feedback_router},
    server_identity::{
        ReadError,
        tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
    },
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};
#[derive(Clone, Default)]
struct Authority(Arc<Mutex<HashMap<(String, String), String>>>);
impl MembershipAuthority for Authority {
    type Error = ();
    async fn membership_id(&self, p: &str, t: &str) -> Result<Option<String>, ()> {
        Ok(self.0.lock().unwrap().get(&(p.into(), t.into())).cloned())
    }
    async fn is_member(&self, p: &str, t: &str) -> Result<bool, ()> {
        Ok(self.0.lock().unwrap().contains_key(&(p.into(), t.into())))
    }
    async fn organizations_for(&self, p: &str) -> Result<Vec<String>, ()> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .keys()
            .filter(|(u, _)| u == p)
            .map(|(_, t)| t.clone())
            .collect())
    }
}
struct Sessions;
#[async_trait]
impl SessionAuthenticator for Sessions {
    async fn authenticate(&self, h: &HeaderMap) -> Result<ServerPrincipal, ReadError> {
        let p = h
            .get(header::COOKIE)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.strip_prefix("fixture="))
            .ok_or(ReadError::Unauthenticated)?;
        if !["alice", "bob", "carol"].contains(&p) {
            return Err(ReadError::Unauthenticated);
        }
        Ok(ServerPrincipal { id: p.into(), display_name: None })
    }
}
fn actor(id: &str) -> ChatActor {
    ChatActor {
        kind: ChatActorKind::User,
        actor_id: id.into(),
        owner_principal_id: id.into(),
        membership_instance: format!("{id}-1"),
        session_ref: None,
    }
}
async fn call(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    user: &str,
    key: &str,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    let method = method.to_owned();
    let path = path.to_owned();
    let user = user.to_owned();
    let key = key.to_owned();
    tokio::task::spawn_blocking(move || { use std::io::{Read,Write}; let mut stream=std::net::TcpStream::connect(addr).unwrap(); let bytes=body.map(|v|v.to_string()).unwrap_or_default(); let request=format!("{} {} HTTP/1.1\r\nHost: localhost\r\nCookie: fixture={}\r\nOrigin: https://fixture.test\r\nIdempotency-Key: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",method,path,user,key,bytes.len(),bytes);stream.write_all(request.as_bytes()).unwrap();let mut response=String::new();stream.read_to_string(&mut response).unwrap();let (head,body)=response.split_once("\r\n\r\n").unwrap();let status=head.split_whitespace().nth(1).unwrap().parse().unwrap();(status,serde_json::from_str(body).unwrap()) }).await.unwrap()
}
struct Config;
impl FeedbackConfig for Config {
    fn target(&self, _: &str, _: &str) -> Option<pharos_server::feedback::Target> {
        Some(pharos_server::feedback::Target {
            owner: "pai".into(),
            repo: "pharos".into(),
            repository_id: 1,
            revision: "1".into(),
            review_required: true,
        })
    }
}
#[tokio::test]
async fn full_size_escaped_payload_and_reviewer_scope_over_real_http() {
    let root = std::env::temp_dir().join(format!(
        "pharos-feedback-http-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let authority = Authority::default();
    for p in ["alice", "bob", "carol"] {
        authority
            .0
            .lock()
            .unwrap()
            .insert((p.into(), "org".into()), format!("{p}-1"));
    }
    let access =
        TenantAccess::initialize(catalog, root.join("mapping.sqlite"), authority.clone()).unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    let store = rt.collaboration().unwrap();
    let alice = actor("alice");
    let bob = actor("bob");
    let channel = store
        .create_channel(&alice, "channel", "Shared")
        .unwrap()
        .channel_id;
    store
        .set_member(&alice, &channel, &bob, "reviewer", true)
        .unwrap();
    let thread = store
        .create_thread(&alice, "thread", &channel, "Issue")
        .unwrap()
        .thread_id;
    let other_thread = store
        .create_thread(&alice, "other-thread", &channel, "Other review")
        .unwrap()
        .thread_id;
    let ledger = pharos_server::feedback::Ledger::open(&rt).unwrap();
    drop(ledger);
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let server_bridge = bridge.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            feedback_router(
                server_bridge,
                Config,
                HashSet::from(["https://fixture.test".into()]),
            ),
        )
        .await
        .unwrap()
    });
    let base = format!(
        "/api/v1/tenants/{}/channels/{channel}/feedback",
        tenant.as_str()
    );
    let absent = serde_json::json!({"title":"Sensitive","body":"Details","configRevision":"1","reviewThreadId":thread,"returnToThread":false});
    assert_eq!(
        call(addr, "POST", &base, "alice", "absent", Some(absent))
            .await
            .0,
        400
    );
    let unknown = serde_json::json!({"title":"Sensitive","body":"Details","securityClass":"unknown","configRevision":"1","reviewThreadId":thread,"returnToThread":false});
    assert_eq!(
        call(addr, "POST", &base, "alice", "unknown", Some(unknown))
            .await
            .0,
        400
    );
    let private = serde_json::json!({"title":"Sensitive","body":"Details","securityClass":"private_security","configRevision":"1","reviewThreadId":thread,"returnToThread":false});
    assert_eq!(
        call(addr, "POST", &base, "alice", "private", Some(private))
            .await
            .0,
        202
    );
    let public = serde_json::json!({"title":"Sensitive","body":"Details","securityClass":"public_feedback","configRevision":"1","reviewThreadId":thread,"returnToThread":false});
    assert_eq!(
        call(
            addr,
            "POST",
            &base,
            "alice",
            "new-key",
            Some(public.clone())
        )
        .await
        .0,
        409
    );
    assert_eq!(
        call(addr, "POST", &base, "bob", "other-user", Some(public))
            .await
            .0,
        202
    );
    let missing_review = serde_json::json!({"title":"No review","body":"Details","securityClass":"public_feedback","configRevision":"1","returnToThread":false});
    assert_eq!(
        call(
            addr,
            "POST",
            &base,
            "alice",
            "missing",
            Some(missing_review)
        )
        .await
        .0,
        400
    );
    let no_source = serde_json::json!({"title":"No source","body":"Details","securityClass":"public_feedback","configRevision":"1","reviewThreadId":thread,"returnToThread":false});
    assert_eq!(
        call(addr, "POST", &base, "alice", "no-source", Some(no_source))
            .await
            .0,
        202
    );
    let body = "\n\"".repeat(8192);
    assert_eq!(body.len(), 16384);
    let payload = serde_json::json!({"title":"Issue","body":body,"securityClass":"public_feedback","configRevision":"1","sourceThreadId":thread,"reviewThreadId":thread,"returnToThread":true});
    let (status, created) =
        call(addr, "POST", &base, "alice", "first", Some(payload.clone())).await;
    assert_eq!(status, 202, "{created}");
    let id = created["receipt"].as_str().unwrap();
    assert_eq!(
        call(addr, "POST", &base, "alice", "first", Some(payload.clone()))
            .await
            .1["receipt"],
        id
    );
    let too_big = serde_json::json!({"title":"Issue","body":format!("{}x",payload["body"].as_str().unwrap()),"securityClass":"public_feedback","configRevision":"1","sourceThreadId":thread,"reviewThreadId":thread,"returnToThread":true});
    assert_eq!(
        call(addr, "POST", &base, "alice", "second", Some(too_big))
            .await
            .0,
        400
    );
    let wrong_review = serde_json::json!({"title":"Issue","body":payload["body"],"securityClass":"public_feedback","configRevision":"1","sourceThreadId":thread,"reviewThreadId":other_thread,"returnToThread":true});
    assert_eq!(
        call(addr, "POST", &base, "alice", "first", Some(wrong_review))
            .await
            .0,
        409
    );
    let wrong_consent = serde_json::json!({"title":"Issue","body":payload["body"],"securityClass":"public_feedback","configRevision":"1","sourceThreadId":thread,"reviewThreadId":thread,"returnToThread":false});
    assert_eq!(
        call(addr, "POST", &base, "alice", "first", Some(wrong_consent))
            .await
            .0,
        409
    );
    assert_eq!(
        call(addr, "GET", &format!("{base}/{id}"), "bob", "none", None)
            .await
            .0,
        404
    );
    let ledger = pharos_server::feedback::Ledger::open(&rt).unwrap();
    let preview = ledger.review_payload(&channel, id).unwrap();
    drop(ledger);
    let source = pharos_server::human_requests::Source {
        kind: "feedback".into(),
        id: id.into(),
        revision: "1".into(),
        hash: preview
            .payload_hash
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    };
    let spec = pharos_server::human_requests::Spec {
        kind: "approval".into(),
        question: "Review".into(),
        options: vec![pharos_server::human_requests::OptionItem {
            id: "approve".into(),
            label: "Approve".into(),
        }],
        eligible: "reviewers".into(),
        expires_at: None,
    };
    let hr = rt
        .create_human_request(&alice, &channel, &thread, "review", &spec, &source)
        .unwrap();
    let path = format!("{base}/{id}/reviews/{}", hr.id);
    assert_eq!(call(addr, "GET", &path, "carol", "none", None).await.0, 404);
    let (status, read) = call(addr, "GET", &path, "bob", "none", None).await;
    assert_eq!(status, 200);
    assert_eq!(read["body"], payload["body"]);
    assert_eq!(read["returnToThread"], true);
    assert!(
        !pharos_server::feedback::Ledger::open(&rt)
            .unwrap()
            .review_viewed(id, &hr.id, "bob", "bob-1", &preview.payload_hash)
            .unwrap()
    );
    let ack = serde_json::json!({"payloadHash":source.hash,"sourceRevision":"1"});
    assert_eq!(
        call(
            addr,
            "POST",
            &format!("{path}/view"),
            "bob",
            "none",
            Some(ack)
        )
        .await
        .0,
        200
    );
    assert!(
        pharos_server::feedback::Ledger::open(&rt)
            .unwrap()
            .review_viewed(id, &hr.id, "bob", "bob-1", &preview.payload_hash)
            .unwrap()
    );
    authority
        .0
        .lock()
        .unwrap()
        .remove(&("bob".into(), "org".into()));
    assert_ne!(call(addr, "GET", &path, "bob", "none", None).await.0, 200);
    task.abort();
}

struct AgentAuthority;
impl pharos_server::agents::Authority for AgentAuthority {
    fn membership_current(&self, tenant: &str, principal: &str, membership: &str) -> bool {
        !tenant.is_empty() && principal == "alice" && membership == "alice-1"
    }
    fn is_admin(&self, _: &str, _: &str, _: &str) -> bool {
        false
    }
}
async fn agent_call(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    token: &str,
    key: &str,
    body: Option<serde_json::Value>,
    cookie: bool,
) -> (u16, serde_json::Value) {
    let (method, path, token, key) = (
        method.to_owned(),
        path.to_owned(),
        token.to_owned(),
        key.to_owned(),
    );
    tokio::task::spawn_blocking(move || {
        use std::io::{Read, Write};
        let bytes = body.map(|b| b.to_string()).unwrap_or_default();
        let cookie = if cookie { "Cookie: fixture=alice\r\n" } else { "" };
        let mut stream = std::net::TcpStream::connect(addr).unwrap();
        write!(stream, "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n{cookie}Idempotency-Key: {key}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}", bytes.len()).unwrap();
        let mut response = String::new(); stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        (head.split_whitespace().nth(1).unwrap().parse().unwrap(), serde_json::from_str(body).unwrap())
    }).await.unwrap()
}
#[tokio::test]
async fn agent_feedback_requires_explicit_capability_and_current_membership() {
    use pharos_server::agents::{Registry, User};
    let root = std::env::temp_dir().join(format!(
        "pharos-agent-feedback-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let catalog = TenantCatalog::initialize(&root).unwrap();
    let authority = Authority::default();
    authority
        .0
        .lock()
        .unwrap()
        .insert(("alice".into(), "org".into()), "alice-1".into());
    let access =
        TenantAccess::initialize(catalog, root.join("mapping.sqlite"), authority.clone()).unwrap();
    let tenant = access.provision("org").unwrap();
    let (_, rt) = access.resolve("alice", &tenant).await.unwrap();
    let store = rt.collaboration().unwrap();
    let alice = actor("alice");
    let channel = store
        .create_channel(&alice, "channel", "Shared")
        .unwrap()
        .channel_id;
    let thread = store
        .create_thread(&alice, "thread", &channel, "Review")
        .unwrap()
        .thread_id;
    pharos_server::feedback::Ledger::open(&rt).unwrap();
    let mut registry = Registry::open(&rt).unwrap();
    let user = User {
        principal: "alice",
        membership: "alice-1",
    };
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 3600;
    let (agent, token) = registry
        .register(
            &AgentAuthority,
            &user,
            "agent",
            None,
            None,
            expiry,
            &["feedback.submit".into()],
        )
        .unwrap();
    let (_, post_only) = registry
        .register(
            &AgentAuthority,
            &user,
            "post",
            None,
            None,
            expiry,
            &["channel.post".into()],
        )
        .unwrap();
    let agent_actor = ChatActor {
        kind: ChatActorKind::Agent,
        actor_id: agent.id.clone(),
        owner_principal_id: agent.owner.clone(),
        membership_instance: agent.membership.clone(),
        session_ref: None,
    };
    store
        .set_member(&alice, &channel, &agent_actor, "member", true)
        .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, feedback_router(bridge, Config, HashSet::new()))
            .await
            .unwrap()
    });
    let base = format!(
        "/api/v1/tenants/{}/channels/{channel}/agent-feedback",
        tenant.as_str()
    );
    let body = serde_json::json!({"title":"Public title","body":"Public body","securityClass":"public_feedback","configRevision":"1","reviewThreadId":thread,"returnToThread":false});
    assert_eq!(
        agent_call(
            addr,
            "POST",
            &base,
            &post_only,
            "k",
            Some(body.clone()),
            false
        )
        .await
        .0,
        403
    );
    assert_eq!(
        agent_call(addr, "POST", &base, &token, "k", Some(body.clone()), true)
            .await
            .0,
        401
    );
    let first = agent_call(addr, "POST", &base, &token, "k", Some(body.clone()), false).await;
    assert_eq!(first.0, 202);
    let recovery = agent_call(
        addr,
        "GET",
        &format!("{base}/requests/k"),
        &token,
        "",
        None,
        false,
    )
    .await;
    assert_eq!(recovery.0, 200);
    assert_eq!(first.1["receipt"], recovery.1["receipt"]);
    let changed = serde_json::json!({"title":"changed","body":"Public body","securityClass":"public_feedback","configRevision":"1","reviewThreadId":thread,"returnToThread":false});
    assert_eq!(
        agent_call(addr, "POST", &base, &token, "k", Some(changed), false)
            .await
            .0,
        409
    );
    registry.revoke(&AgentAuthority, &user, &agent.id).unwrap();
    assert_eq!(
        agent_call(
            addr,
            "GET",
            &format!("{base}/requests/k"),
            &token,
            "",
            None,
            false
        )
        .await
        .0,
        401
    );
    task.abort();
}
