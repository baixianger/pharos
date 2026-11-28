#![cfg(feature = "server-identity")]
//! Real framework sessions and membership over TCP, using fresh synthetic SQLite stores.
#[path = "../../pharos-server/tests/support/identity.rs"]
mod identity_fixture;
use axum::Router;
use better_auth::integrations::axum::AxumIntegration;
use pharos_api::identity::{ServerPrincipal, ServerTenant, ServerTenantList};
use pharos_http::server_identity::{
    server_identity_router,
    tenant_bridge::{BetterAuthSessions, IdentityTenantBridge},
};
use pharos_server::{TenantCatalog, identity::IdentityMembership, tenant_access::TenantAccess};
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn framework_sessions_and_membership_drive_real_server_reads() {
    use std::os::unix::fs::DirBuilderExt;
    let evidence = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../internal/evidence/2026-11-22-server-identity-api");
    let root = evidence.join(format!("real-http-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let fixture =
        identity_fixture::setup_in_with_port_and_origin(&root, 0, Some("http://127.0.0.1:5173"))
            .await;
    let catalog = TenantCatalog::initialize(root.join("catalog")).unwrap();
    let access = TenantAccess::initialize(
        catalog,
        root.join("mapping.sqlite"),
        IdentityMembership::new(&fixture.store),
    )
    .unwrap();
    let bridge = Arc::new(IdentityTenantBridge {
        sessions: BetterAuthSessions(fixture.auth.clone()),
        tenants: access,
    });
    let app = Router::new()
        .nest("/auth", fixture.auth.clone().axum_router())
        .with_state(fixture.auth.clone())
        .merge(server_identity_router(bridge.clone()));
    let server = tokio::spawn(async move { axum::serve(fixture.listener, app).await.unwrap() });
    let client = fixture.client;
    let base = fixture.base;
    let alice = identity_fixture::signup(&client, &base, "alice@example.test").await;
    let bob = identity_fixture::signup(&client, &base, "bob@example.test").await;
    async fn create_org(client: &reqwest::Client, base: &str, cookie: &str, slug: &str) -> String {
        let response = client
            .post(format!("{base}/auth/organization/create"))
            .header("cookie", cookie)
            .header("origin", base)
            .json(&json!({"name": slug, "slug": slug}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200, "organization create");
        response.json::<serde_json::Value>().await.unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    let org_a = create_org(&client, &base, &alice, "org-a").await;
    let org_b = create_org(&client, &base, &bob, "org-b").await;
    let a = bridge.tenants.provision(&org_a).unwrap();
    let b = bridge.tenants.provision(&org_b).unwrap();
    // Nonempty same-id records in both stores. No business resource endpoint exists yet.
    let principal_a = principal_id(&client, &base, &alice).await;
    let principal_b = principal_id(&client, &base, &bob).await;
    for (id, value, principal) in [(&a, "a", &principal_a), (&b, "b", &principal_b)] {
        let (_, runtime) = bridge.tenants.resolve(principal, id).await.unwrap();
        let db = runtime.open_database().unwrap();
        db.execute_batch("CREATE TABLE sample(id TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        db.execute("INSERT INTO sample VALUES ('same-id', ?1)", [value])
            .unwrap();
        let actual: String = db
            .query_row("SELECT value FROM sample WHERE id='same-id'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(actual, value);
    }
    assert!(matches!(
        bridge.tenants.resolve(&principal_a, &b).await,
        Err(pharos_server::tenant_access::AccessError::Denied)
    ));
    assert!(matches!(
        bridge.tenants.resolve(&principal_b, &a).await,
        Err(pharos_server::tenant_access::AccessError::Denied)
    ));
    for (cookie, other, id, org) in [(&alice, &bob, &a, &org_a), (&bob, &alice, &b, &org_b)] {
        let me = principal_id(&client, &base, cookie).await;
        let response = client
            .get(format!("{base}/api/v1/tenants"))
            .header("cookie", cookie)
            .header("x-principal-id", "forged")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert!(response.headers().get("set-cookie").is_none());
        let list = response.json::<ServerTenantList>().await.unwrap();
        assert_eq!(
            list.tenants,
            vec![ServerTenant {
                tenant_id: id.as_str().into(),
                org_id: org.clone()
            }]
        );
        let own = client
            .get(format!("{base}/api/v1/tenants/{}", id.as_str()))
            .header("cookie", cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(own.status(), 200);
        assert_eq!(own.json::<ServerTenant>().await.unwrap(), list.tenants[0]);
        let response = client
            .get(format!("{base}/api/v1/tenants/{}", id.as_str()))
            .header("cookie", other)
            .header("x-principal-id", &me)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
        assert_eq!(
            response.json::<serde_json::Value>().await.unwrap()["error"]["code"],
            "forbidden"
        );
    }
    // Retain consumer samples with synthetic IDs and no credential headers or values.
    let mut samples = Vec::new();
    for (path, cookie) in [
        ("/api/v1/me".to_owned(), alice.as_str()),
        ("/api/v1/tenants".to_owned(), alice.as_str()),
        (format!("/api/v1/tenants/{}", a.as_str()), alice.as_str()),
        (format!("/api/v1/tenants/{}", b.as_str()), alice.as_str()),
        ("/api/v1/me".to_owned(), ""),
    ] {
        let response = client
            .get(format!("{base}{path}"))
            .header("cookie", cookie)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        let cache_control = response
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let body: serde_json::Value = response.json().await.unwrap();
        samples
            .push(json!({"path":path, "status":status, "cacheControl":cache_control, "body":body}));
    }
    std::fs::write(
        root.join("read-samples.json"),
        serde_json::to_vec_pretty(&samples).unwrap(),
    )
    .unwrap();
    // Temporarily make only the mapping store unavailable, then restore it before asserting.
    let mapping = root.join("mapping.sqlite");
    let displaced = root.join("mapping-unavailable.sqlite");
    std::fs::rename(&mapping, &displaced).unwrap();
    let unavailable = client
        .get(format!("{base}/api/v1/tenants"))
        .header("cookie", &alice)
        .send()
        .await
        .unwrap();
    std::fs::rename(&displaced, &mapping).unwrap();
    assert_eq!(unavailable.status(), 503);
    let unavailable_body: serde_json::Value = unavailable.json().await.unwrap();
    assert_eq!(unavailable_body["error"]["code"], "unavailable");
    // Real organization membership changes must affect an already-issued session.
    let invitation = client
        .post(format!("{base}/auth/organization/invite-member"))
        .header("cookie", &alice)
        .header("origin", &base)
        .json(&json!({"email":"bob@example.test", "role":"member", "organizationId":org_a}))
        .send()
        .await
        .unwrap();
    assert_eq!(invitation.status(), 200, "invite member");
    let invitation: serde_json::Value = invitation.json().await.unwrap();
    let invitation_id = invitation["id"].as_str().expect("invitation id");
    let accepted = client
        .post(format!("{base}/auth/organization/accept-invitation"))
        .header("cookie", &bob)
        .header("origin", &base)
        .json(&json!({"invitationId":invitation_id}))
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), 200, "accept invitation");
    assert_eq!(
        client
            .get(format!("{base}/api/v1/tenants/{}", a.as_str()))
            .header("cookie", &bob)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let removed = client
        .post(format!("{base}/auth/organization/remove-member"))
        .header("cookie", &alice)
        .header("origin", &base)
        .json(&json!({"organizationId":org_a,"memberIdOrEmail":"bob@example.test"}))
        .send()
        .await
        .unwrap();
    assert_eq!(removed.status(), 200, "remove member");
    assert_eq!(
        client
            .get(format!("{base}/api/v1/tenants/{}", a.as_str()))
            .header("cookie", &bob)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let remaining = client
        .get(format!("{base}/api/v1/tenants"))
        .header("cookie", &bob)
        .send()
        .await
        .unwrap()
        .json::<ServerTenantList>()
        .await
        .unwrap();
    assert_eq!(
        remaining.tenants,
        vec![ServerTenant {
            tenant_id: b.as_str().into(),
            org_id: org_b.clone()
        }]
    );
    for (path, cookie, status) in [
        ("/api/v1/me", "", 401),
        ("/api/v1/me", "session=forged", 401),
        ("/api/v1/tenants/forged", &alice, 403),
        ("/api/v1/tenants/%FF", &alice, 400),
    ] {
        let response = client
            .get(format!("{base}{path}"))
            .header("cookie", cookie)
            .send()
            .await
            .unwrap();
        let actual_status = response.status();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let body = response.text().await.unwrap();
        if path.ends_with("%FF") {
            std::fs::write(root.join("invalid-path-response.json"), serde_json::to_vec_pretty(&json!({"status":actual_status.as_u16(), "contentType":content_type, "body":body})).unwrap()).unwrap();
        }
        assert_eq!(actual_status.as_u16(), status, "{path}");
    }
    let rejected = client
        .post(format!("{base}/auth/sign-out"))
        .header("cookie", &alice)
        .header("origin", "http://127.0.0.1:5999")
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), 403);
    assert_eq!(
        client
            .get(format!("{base}/api/v1/me"))
            .header("cookie", &alice)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let response = client
        .post(format!("{base}/auth/sign-out"))
        .header("cookie", &alice)
        .header("origin", "http://127.0.0.1:5173")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        client
            .get(format!("{base}/api/v1/me"))
            .header("cookie", &alice)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    server.abort();
}
async fn principal_id(client: &reqwest::Client, base: &str, cookie: &str) -> String {
    let response = client
        .get(format!("{base}/api/v1/me"))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    response.json::<ServerPrincipal>().await.unwrap().id
}
