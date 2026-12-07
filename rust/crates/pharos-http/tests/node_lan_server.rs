#![cfg(feature = "server-identity")]
//! Real loopback HTTP and SQLite, with synthetic identities and membership authority.
use async_trait::async_trait;
use axum::http::{HeaderMap, header};
use ed25519_dalek::Signer;
use pharos_api::identity::ServerPrincipal;
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::{
    TenantCatalog,
    nodes::NodeStore,
    tenant_access::{MembershipAuthority, TenantAccess},
};
use pharos_server_http::{
    nodes::nodes_router,
    server_identity::{
        ReadError,
        tenant_bridge::{IdentityTenantBridge, SessionAuthenticator},
    },
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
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

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_server_and_lan_tls_recheck_authorization() {
    use pharos_http::{build_node_state, NodeOptions, SessionAdapterChoice, node_lan::{NodeLan, router}, node_lan_authority::LanIdentity};
    use pharos_iroh::{MeshTcpEndpoint, MeshTransportExchange, TcpPeerAddress};
    use iroh::SecretKey;
    use std::{os::unix::fs::PermissionsExt, time::Duration};
    use tower::ServiceExt;
    use axum::{body::{Body, to_bytes}, http::{Request, StatusCode}};
    use serde_json::{json, Value};

    let temp=tempfile::tempdir().unwrap();
    let root=temp.path().join("server");
    let catalog=TenantCatalog::initialize(&root).unwrap();
    let authority=Authority::default();
    for (p,m) in [("alice","alice-1"),("bob","bob-1")] {authority.0.lock().unwrap().insert((p.into(),"org-a".into()),m.into());}
    let access=TenantAccess::initialize(catalog,root.join("mapping.sqlite"),authority).unwrap();
    let tenant=access.provision("org-a").unwrap();
    let nodes=NodeStore::initialize(root.join("nodes.sqlite")).unwrap();
    let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin=format!("http://{}",listener.local_addr().unwrap());
    let app=nodes_router(Arc::new(IdentityTenantBridge{sessions:Sessions,tenants:access}),nodes.clone(),origin.clone(),[origin.clone()].into_iter().collect());
    let server=tokio::spawn(async move {axum::serve(listener,app).await.unwrap()});

    let make = |name:&str, principal:&str, membership:&str| {
        let dir=temp.path().join(name);std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir,std::fs::Permissions::from_mode(0o700)).unwrap();
        let identity=pharos_mesh::load_or_init_node_control(&dir,name).unwrap();
        let key=pharos_mesh::load_signing_key(&dir).unwrap();
        let challenge=nodes.challenge(tenant.as_str(),principal,&origin).unwrap();
        let proof=EnrollmentProof{version:1,server_origin:origin.clone(),tenant:tenant.as_str().into(),principal:principal.into(),challenge_id:challenge.id,nonce:challenge.nonce,expires_at:challenge.expires_at,local_node_id:identity.device_id.clone(),public_key:hex::encode(key.verifying_key().as_bytes())};
        let sig=hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
        let (binding,token)=nodes.enroll(tenant.as_str(),principal,&origin,&proof,&sig,membership).unwrap();
        let path=dir.join("device.json");
        std::fs::write(&path,serde_json::to_vec(&json!({"bindingVersion":1,"base":format!("{origin}/"),"origin":format!("{origin}/"),"tenant":tenant.as_str(),"nodeId":binding.node_id,"localNodeId":identity.device_id,"credential":token})).unwrap()).unwrap();
        std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
        let state=build_node_state(NodeOptions{data_dir:dir.clone(),identity:identity.clone(),session_adapter:SessionAdapterChoice::None}).unwrap();
        state.hosts.set_discovery_root(&dir);state.hosts.set_agent_override(&identity.device_id,vec![]);
        let lan=LanIdentity{device_path:path,data_dir:dir,local_node_id:identity.device_id.clone()};
        (state,lan,binding,key)
    };
    let (a,ia,ba,ka)=make("a","alice","alice-1");
    let (b,ib,bb,kb)=make("b","alice","alice-1");
    let (c,ic,_bc,kc)=make("c","bob","bob-1");
    let a=NodeLan::start(a,ia,"127.0.0.1:0".parse().unwrap()).await;
    let b=NodeLan::start(b,ib,"127.0.0.1:0".parse().unwrap()).await;
    let c=NodeLan::start(c,ic,"127.0.0.1:0".parse().unwrap()).await;
    let deadline=tokio::time::Instant::now()+Duration::from_secs(15);
    while a.local_addr().await.is_none() || b.local_addr().await.is_none() || c.local_addr().await.is_none() {
        assert!(tokio::time::Instant::now()<deadline,"temporary LAN endpoints did not start");tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let baddr=b.local_addr().await.unwrap();
    let req=|method:&str,uri:String,body:Value| Request::builder().method(method).uri(uri).header("content-type","application/json").body(Body::from(body.to_string())).unwrap();
    let get=|uri:String| Request::builder().uri(uri).body(Body::empty()).unwrap();
    let route=format!("/api/v1/node/lan/peers/{}/route",bb.node_id);
    assert_eq!(router(a.clone()).oneshot(req("PUT",route,json!({"host":"127.0.0.1","port":baddr.port()}))).await.unwrap().status(),StatusCode::OK);
    let aaddr=a.local_addr().await.unwrap();
    assert_eq!(router(b.clone()).oneshot(req("PUT",format!("/api/v1/node/lan/peers/{}/route",ba.node_id),json!({"host":"127.0.0.1","port":aaddr.port()}))).await.unwrap().status(),StatusCode::OK);
    for (client,target_id) in [(a.clone(),&bb.node_id),(b.clone(),&ba.node_id)] {
        for kind in ["sessions","usage"] {
            let response=router(client.clone()).oneshot(get(format!("/api/v1/node/lan/peers/{target_id}/{kind}"))).await.unwrap();
            assert_eq!(response.status(),StatusCode::OK,"{kind}");let body:Value=serde_json::from_slice(&to_bytes(response.into_body(),1024*1024).await.unwrap()).unwrap();
            assert_eq!(body["source"],"lan");assert_eq!(body["serverNodeId"],*target_id);
            if kind=="sessions" {let parsed:pharos_api::MachineSessionsResponse=serde_json::from_value(body).unwrap();assert!(!parsed.machine_id.is_empty());}
            else {let _:pharos_api::MachineUsageSnapshot=serde_json::from_value(body).unwrap();}
        }
    }
    assert_eq!(router(c.clone()).oneshot(req("PUT",format!("/api/v1/node/lan/peers/{}/route",bb.node_id),json!({"host":"127.0.0.1","port":baddr.port()}))).await.unwrap().status(),StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(router(a.clone()).oneshot(req("POST",format!("/api/v1/node/lan/peers/{}/sessions",bb.node_id),json!({}))).await.unwrap().status(),StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(router(a.clone()).oneshot(get(format!("/api/v1/node/lan/peers/{}/delete",bb.node_id))).await.unwrap().status(),StatusCode::NOT_FOUND);

    let key=SecretKey::from_bytes(&ka.to_bytes());let target=SecretKey::from_bytes(&kb.to_bytes()).public();
    let raw=MeshTcpEndpoint::bind_node_read("127.0.0.1:0".parse().unwrap(),key,vec![target]).await.unwrap();
    let address=TcpPeerAddress{host:"127.0.0.1".into(),port:baddr.port()};
    let mut payload=json!({"version":1,"id":"fixture","origin":origin,"tenant":tenant.as_str(),"caller":ba.node_id,"callerLocal":ba.local_node_id,"target":bb.node_id,"targetLocal":bb.local_node_id,"owner":"alice","operation":{"kind":"delete"}});
    for operation in ["unknown","local-mismatch"] {
        if operation=="local-mismatch" {payload["operation"]=json!({"kind":"sessions"});payload["targetLocal"]=json!("incorrect-local");}
        let result=raw.exchange(target,&address,MeshTransportExchange{header:serde_json::to_vec(&payload).unwrap(),body:None},Duration::from_secs(5)).await;
        let result=result.expect("authorized TLS peer must connect");
        assert_eq!(result.header,b"null", "{operation} must be rejected");assert!(result.body.is_none());
    }
    let stranger=MeshTcpEndpoint::bind_node_read("127.0.0.1:0".parse().unwrap(),SecretKey::from_bytes(&kc.to_bytes()),vec![target]).await.unwrap();
    let attempt=stranger.exchange(target,&address,MeshTransportExchange{header:serde_json::to_vec(&payload).unwrap(),body:None},Duration::from_secs(5)).await;
    assert!(attempt.is_err(),"foreign principal must not pass the TLS allowlist");
    stranger.close().await;
    nodes.revoke(tenant.as_str(),"alice",&ba.node_id).unwrap();
    assert_eq!(router(a.clone()).oneshot(get(format!("/api/v1/node/lan/peers/{}/sessions",bb.node_id))).await.unwrap().status(),StatusCode::SERVICE_UNAVAILABLE);
    payload["targetLocal"]=json!(bb.local_node_id);payload["operation"]=json!({"kind":"sessions"});
    let denied=raw.exchange(target,&address,MeshTransportExchange{header:serde_json::to_vec(&payload).unwrap(),body:None},Duration::from_secs(5)).await.expect("old TLS allowlist remains active");
    assert_eq!(denied.header,b"null");assert!(denied.body.is_none());
    raw.close().await;a.shutdown().await;b.shutdown().await;c.shutdown().await;server.abort();
}
