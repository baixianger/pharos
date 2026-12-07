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
    human_requests::human_requests_router,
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
#[tokio::test]
async fn decision_authority_replay_and_recovery_over_http() {
    let root = std::env::temp_dir().join(format!(
        "pharos-human-http-{}",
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
    // provision() already installs collaboration before publishing ready.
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
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: Sessions,
        tenants: access,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            human_requests_router(bridge, HashSet::from(["https://fixture.test".into()])),
        )
        .await
        .unwrap()
    });
    let base = format!("/api/v1/tenants/{}/channels/{channel}", tenant.as_str());
    let list = format!("{base}/human-requests");
    let create = format!("{base}/threads/{thread}/human-requests");
    let payload = serde_json::json!({"kind":"choice","question":"Choose","options":[{"id":"a","label":"A"}],"eligible":"reviewers","expiresAt":null});
    assert_eq!(
        call(
            addr,
            "POST",
            &create,
            "carol",
            "create",
            Some(payload.clone())
        )
        .await
        .0,
        404
    );
    let (status, body) = call(addr, "POST", &create, "alice", "create", Some(payload)).await;
    assert_eq!(status, 200);
    let id = body["request"]["id"].as_str().unwrap();
    let decide = format!("{list}/{id}/decisions");
    let answer = serde_json::json!({"revision":1,"answer":{"optionId":"a","text":null}});
    assert_eq!(
        call(
            addr,
            "POST",
            &decide,
            "bob",
            "decision",
            Some(serde_json::json!({"revision":2,"answer":{"optionId":"a","text":null}}))
        )
        .await
        .0,
        409
    );
    let (status, decision) = call(
        addr,
        "POST",
        &decide,
        "bob",
        "decision",
        Some(answer.clone()),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(decision["decision"]["delivery"], "pending");
    assert_eq!(
        call(
            addr,
            "POST",
            &decide,
            "bob",
            "decision",
            Some(answer.clone())
        )
        .await
        .1,
        decision
    );
    assert_eq!(
        call(addr, "POST", &decide, "bob", "other", Some(answer))
            .await
            .0,
        409
    );
    assert_eq!(
        call(addr, "GET", &list, "alice", "read", None).await.1["requests"][0]["state"],
        "answered"
    );
    authority
        .0
        .lock()
        .unwrap()
        .remove(&("bob".into(), "org".into()));
    assert_eq!(call(addr, "GET", &list, "bob", "read", None).await.0, 403);
    task.abort();
}
