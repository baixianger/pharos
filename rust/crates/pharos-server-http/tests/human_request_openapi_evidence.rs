#![cfg(feature = "server-identity")]
//! Actual loopback HTTP against synthetic tenant identities and SQLite.
use async_trait::async_trait;
use axum::http::{header, HeaderMap};
use pharos_api::identity::ServerPrincipal;
use pharos_server::{
    collaboration::{ChatActor, ChatActorKind},
    tenant_access::{MembershipAuthority, TenantAccess},
    TenantCatalog,
};
use pharos_server_http::{
    human_requests::human_requests_router,
    server_identity::{
        tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
        ReadError,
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
) -> (u16, serde_json::Value, bool) {
    let method = method.to_owned();
    let path = path.to_owned();
    let user = user.to_owned();
    let key = key.to_owned();
    tokio::task::spawn_blocking(move || { use std::io::{Read,Write}; let mut stream=std::net::TcpStream::connect(addr).unwrap(); let bytes=body.map(|v|v.to_string()).unwrap_or_default(); let request=format!("{} {} HTTP/1.1\r\nHost: localhost\r\nCookie: fixture={}\r\nOrigin: https://fixture.test\r\nIdempotency-Key: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",method,path,user,key,bytes.len(),bytes);stream.write_all(request.as_bytes()).unwrap();let mut response=String::new();stream.read_to_string(&mut response).unwrap();let (head,body)=response.split_once("\r\n\r\n").unwrap();let status=head.split_whitespace().nth(1).unwrap().parse().unwrap();(status,serde_json::from_str(body).unwrap(),head.lines().any(|line| line.eq_ignore_ascii_case("cache-control: no-store"))) }).await.unwrap()
}
#[tokio::test]
async fn capture_human_request_contract_http() {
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
    let mut records = Vec::new();
    let payload = serde_json::json!({"kind":"choice","question":"Choose","options":[{"id":"a","label":"A"}],"eligible":"reviewers","expiresAt":null});
    let (status, response, cache) = call(
        addr,
        "POST",
        &create,
        "alice",
        "create",
        Some(payload.clone()),
    )
    .await;
    assert_eq!(status, 200);
    assert!(cache);
    let id = response["request"]["id"].as_str().unwrap().to_owned();
    records.push(serde_json::json!({"operationId":"createServerHumanRequest","status":status,"cacheControl":"no-store","request":payload,"response":response}));
    let (status,response,cache) = call(addr,"POST",&create,"carol","create",Some(serde_json::json!({"kind":"choice","question":"Choose","options":[{"id":"a","label":"A"}],"eligible":"reviewers","expiresAt":null}))).await;
    assert_eq!(status, 404);
    assert!(cache);
    records.push(serde_json::json!({"operationId":"createServerHumanRequest","status":status,"cacheControl":"no-store","request":null,"response":response}));
    let decide = format!("{list}/{id}/decisions");
    let answer = serde_json::json!({"revision":1,"answer":{"optionId":"a","text":null}});
    let (status, response, cache) = call(
        addr,
        "POST",
        &decide,
        "bob",
        "bad",
        Some(serde_json::json!({"revision":2,"answer":{"optionId":"a","text":null}})),
    )
    .await;
    assert_eq!(status, 409);
    assert!(cache);
    records.push(serde_json::json!({"operationId":"decideServerHumanRequest","status":status,"cacheControl":"no-store","request":null,"response":response}));
    let (status, response, cache) = call(
        addr,
        "POST",
        &decide,
        "bob",
        "decision",
        Some(answer.clone()),
    )
    .await;
    assert_eq!(status, 200);
    assert!(cache);
    records.push(serde_json::json!({"operationId":"decideServerHumanRequest","status":status,"cacheControl":"no-store","request":answer,"response":response}));
    let (status, response, cache) = call(addr, "GET", &list, "alice", "read", None).await;
    assert_eq!(status, 200);
    assert!(cache);
    records.push(serde_json::json!({"operationId":"listServerHumanRequests","status":status,"cacheControl":"no-store","request":null,"response":response}));
    authority
        .0
        .lock()
        .unwrap()
        .remove(&("bob".into(), "org".into()));
    let (status, response, cache) = call(addr, "GET", &list, "bob", "read", None).await;
    assert_eq!(status, 403);
    assert!(cache);
    records.push(serde_json::json!({"operationId":"listServerHumanRequests","status":status,"cacheControl":"no-store","request":null,"response":response}));
    task.abort();
    if let Ok(path) = std::env::var("PHAROS_HUMAN_SCHEMA_EVIDENCE") {
        std::fs::write(path, serde_json::to_vec_pretty(&records).unwrap()).unwrap();
    }
}
