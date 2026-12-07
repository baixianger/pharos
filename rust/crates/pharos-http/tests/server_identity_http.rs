//! Real TCP consumer of the isolated router. Fake authority tests the seam, not auth integration.
use async_trait::async_trait;
use axum::http::HeaderMap;
use pharos_api::identity::{ServerPrincipal, ServerTenant, ServerTenantList};
use pharos_http::server_identity::{ReadError, ServerIdentityAccess, server_identity_router};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

struct Fixture {
    revoked: AtomicBool,
}
#[async_trait]
impl ServerIdentityAccess for Fixture {
    async fn principal(&self, h: &HeaderMap) -> Result<ServerPrincipal, ReadError> {
        match h.get("cookie").and_then(|v| v.to_str().ok()) {
            Some("session=alice") => Ok(ServerPrincipal { id: "alice".into(), display_name: None }),
            Some("session=bob") => Ok(ServerPrincipal { id: "bob".into(), display_name: None }),
            Some("session=down") => Err(ReadError::Unavailable),
            _ => Err(ReadError::Unauthenticated),
        }
    }
    async fn tenants(&self, p: &ServerPrincipal) -> Result<Vec<ServerTenant>, ReadError> {
        if self.revoked.load(Ordering::SeqCst) && p.id == "alice" {
            return Ok(vec![]);
        }
        Ok(vec![grant(&p.id)])
    }
    async fn tenant(&self, p: &ServerPrincipal, id: &str) -> Result<ServerTenant, ReadError> {
        if self.revoked.load(Ordering::SeqCst) && p.id == "alice" {
            return Err(ReadError::Denied);
        }
        let tenant = grant(&p.id);
        if tenant.tenant_id == id {
            Ok(tenant)
        } else {
            Err(ReadError::Denied)
        }
    }
}
fn grant(user: &str) -> ServerTenant {
    if user == "alice" {
        ServerTenant {
            tenant_id: "tenant-a".into(),
            org_id: "org-a".into(),
        }
    } else {
        ServerTenant {
            tenant_id: "tenant-b".into(),
            org_id: "org-b".into(),
        }
    }
}
#[tokio::test]
async fn tcp_consumer_and_authorization_boundary() {
    let fixture = Arc::new(Fixture {
        revoked: AtomicBool::new(false),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = server_identity_router(fixture.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::new();
    let base = format!("http://{addr}");
    for (user, cookie) in [("alice", "session=alice"), ("bob", "session=bob")] {
        let response = client
            .get(format!("{base}/api/v1/me"))
            .header("cookie", cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert!(response.headers().get("set-cookie").is_none());
        assert_eq!(response.json::<ServerPrincipal>().await.unwrap().id, user);
        let response = client
            .get(format!("{base}/api/v1/tenants"))
            .header("cookie", cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.json::<ServerTenantList>().await.unwrap().tenants,
            vec![grant(user)]
        );
        let own = grant(user);
        let response = client
            .get(format!("{base}/api/v1/tenants/{}", own.tenant_id))
            .header("cookie", cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(response.json::<ServerTenant>().await.unwrap(), own);
    }
    for (cookie, path, status, code) in [
        ("", "/api/v1/me", 401, "unauthorized"),
        (
            "session=alice",
            "/api/v1/tenants/tenant-b",
            403,
            "forbidden",
        ),
        ("session=bob", "/api/v1/tenants/forged", 403, "forbidden"),
        ("session=down", "/api/v1/tenants", 503, "unavailable"),
    ] {
        let response = client
            .get(format!("{base}{path}"))
            .header("cookie", cookie)
            .header("x-principal-id", "bob")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), status);
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(body["error"]["code"], code);
        assert_eq!(body["contractsVersion"], pharos_api::CONTRACTS_VERSION);
        assert!(!body.to_string().contains(cookie) || cookie.is_empty());
    }
    fixture.revoked.store(true, Ordering::SeqCst);
    assert_eq!(
        client
            .get(format!("{base}/api/v1/tenants/tenant-a"))
            .header("cookie", "session=alice")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    server.abort();
}
