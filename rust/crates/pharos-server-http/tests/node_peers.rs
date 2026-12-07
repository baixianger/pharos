#![cfg(feature = "server-identity")]
//! Real loopback HTTP and SQLite, with synthetic identities and membership authority.
use async_trait::async_trait;
use axum::http::{HeaderMap, header};
use ed25519_dalek::{Signer, SigningKey};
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
async fn peers_require_current_same_account_node_credential() {
    let tmp=tempfile::tempdir().unwrap();
    let root=tmp.path().join("data");
    let catalog=TenantCatalog::initialize(&root).unwrap();
    let authority=Authority::default();
    for (p,m) in [("alice","alice-1"),("bob","bob-1")] { authority.0.lock().unwrap().insert((p.into(),"org-a".into()),m.into()); }
    let access=TenantAccess::initialize(catalog,root.join("mapping.sqlite"),authority.clone()).unwrap();
    let tenant=access.provision("org-a").unwrap();
    let nodes=NodeStore::initialize(root.join("nodes.sqlite")).unwrap();
    let (a,token)=enroll(&nodes,tenant.as_str(),"alice","alice-1",7);
    let (b,_)=enroll(&nodes,tenant.as_str(),"alice","alice-1",8);
    let (foreign,_)=enroll(&nodes,tenant.as_str(),"bob","bob-1",9);
    let bridge=Arc::new(IdentityTenantBridge{sessions:Sessions,tenants:access});
    let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();let addr=listener.local_addr().unwrap();
    let router=nodes_router(bridge,nodes.clone(),"https://fixture.test".into(),["https://fixture.test".to_owned()].into_iter().collect());
    let server=tokio::spawn(async move {axum::serve(listener,router).await.unwrap()});
    let client=reqwest::Client::new();let base=format!("http://{addr}/api/v1/tenants/{}/nodes/me/peers",tenant.as_str());
    let list=client.get(&base).bearer_auth(&token).send().await.unwrap();assert_eq!(list.status(),200);
    let list:serde_json::Value=list.json().await.unwrap();assert_eq!(list["nodeId"],a);assert_eq!(list["serverOrigin"],"https://fixture.test");assert_eq!(list["peers"].as_array().unwrap().len(),1);assert_eq!(list["peers"][0]["peerNodeId"],b);
    let peer=client.get(format!("{base}/{b}")).bearer_auth(&token).send().await.unwrap();assert_eq!(peer.status(),200);let peer:serde_json::Value=peer.json().await.unwrap();assert_eq!(peer["serverOrigin"],"https://fixture.test");
    for id in [&a,&foreign,"ed25519:bad"] { assert_eq!(client.get(format!("{base}/{id}")).bearer_auth(&token).send().await.unwrap().status(),403); }
    assert_eq!(client.get(&base).bearer_auth("fixture-alice").send().await.unwrap().status(),401);
    assert_eq!(client.get(&base).bearer_auth(&token).header("cookie","fixture=alice").send().await.unwrap().status(),401);
    nodes.revoke(tenant.as_str(),"alice",&b).unwrap();
    assert_eq!(client.get(format!("{base}/{b}")).bearer_auth(&token).send().await.unwrap().status(),403);
    nodes.revoke(tenant.as_str(),"alice",&a).unwrap();
    let (replacement,replacement_token)=enroll(&nodes,tenant.as_str(),"alice","alice-1",7);assert_eq!(replacement,a);
    assert!(nodes.credential_snapshot(&token).is_err());
    assert_eq!(client.get(&base).bearer_auth(&token).send().await.unwrap().status(),401);
    authority.0.lock().unwrap().insert(("alice".into(),"org-a".into()),"new-membership".into());
    assert_eq!(client.get(&base).bearer_auth(&replacement_token).send().await.unwrap().status(),403);
    server.abort();
}
