#![cfg(feature = "server-identity")]
//! Real TCP Project writes against fresh tenant and identity stores.
#[path = "../../pharos-server/tests/support/identity.rs"]
mod identity_fixture;
use axum::Router;
use better_auth::integrations::axum::AxumIntegration;
use pharos_http::{
    server_identity::{
        server_identity_router,
        tenant_bridge::{BetterAuthSessions, IdentityTenantBridge},
    },
    tenant_projects::{tenant_bridge::ProjectTenantBridge, tenant_projects_router},
};
use pharos_server::{TenantCatalog, identity::IdentityMembership, tenant_access::TenantAccess};
use serde_json::{Value, json};
use std::sync::Arc;

#[tokio::test]
async fn real_projects_auth_origin_idempotency_and_isolation() {
    use std::os::unix::fs::DirBuilderExt;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../internal/evidence/2026-11-22-server-identity-api")
        .join(format!("projects-http-{}", uuid::Uuid::new_v4()));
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
        .with_state(fixture.auth)
        .merge(server_identity_router(bridge.clone()))
        .merge(tenant_projects_router(
            Arc::new(ProjectTenantBridge(bridge.clone())),
            ["http://127.0.0.1:5173".to_string()].into_iter().collect(),
        ));
    let server = tokio::spawn(async move { axum::serve(fixture.listener, app).await.unwrap() });
    let client = fixture.client;
    let base = fixture.base;
    let origin = "http://127.0.0.1:5173";
    let alice = identity_fixture::signup(&client, &base, "alice@example.test").await;
    let bob = identity_fixture::signup(&client, &base, "bob@example.test").await;
    async fn org(c: &reqwest::Client, b: &str, cookie: &str, slug: &str) -> String {
        let r = c
            .post(format!("{b}/auth/organization/create"))
            .header("cookie", cookie)
            .header("origin", b)
            .json(&json!({"name":slug,"slug":slug}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        r.json::<Value>().await.unwrap()["id"]
            .as_str()
            .unwrap()
            .into()
    }
    let org_a = org(&client, &base, &alice, "project-org-a").await;
    let org_b = org(&client, &base, &bob, "project-org-b").await;
    let a = bridge.tenants.provision(&org_a).unwrap();
    let b = bridge.tenants.provision(&org_b).unwrap();
    let route = format!("{base}/api/v1/tenants/{}/projects", a.as_str());
    let create = json!({"name":"Same Name","location":{"hostId":"host-a","path":"/work/one"}});
    for bad in [None, Some("null"), Some("http://127.0.0.1:5999")] {
        let mut req = client
            .post(&route)
            .header("cookie", &alice)
            .header("idempotency-key", "bad-origin")
            .json(&create);
        if let Some(v) = bad {
            req = req.header("origin", v);
        }
        assert_eq!(req.send().await.unwrap().status(), 403);
    }
    let created = client
        .post(&route)
        .header("cookie", &alice)
        .header("origin", origin)
        .header("idempotency-key", "create-1")
        .json(&create)
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 201);
    let original = created.json::<Value>().await.unwrap();
    let id = original["projectId"].as_str().unwrap();
    let repeat = client
        .post(&route)
        .header("cookie", &alice)
        .header("origin", origin)
        .header("idempotency-key", "create-1")
        .json(&create)
        .send()
        .await
        .unwrap();
    assert_eq!(repeat.status(), 201);
    assert_eq!(repeat.json::<Value>().await.unwrap(), original);
    let locations = format!("{route}/{id}/locations");
    for (host, path) in [
        ("host-a", "/work/two"),
        ("host-b", "/different/name"),
        ("host-c", "/third"),
    ] {
        let body = json!({"hostId":host,"path":path});
        for _ in 0..2 {
            assert_eq!(
                client
                    .put(&locations)
                    .header("cookie", &alice)
                    .header("origin", origin)
                    .json(&body)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                200
            );
        }
    }
    let again = client
        .post(&route)
        .header("cookie", &alice)
        .header("origin", origin)
        .header("idempotency-key", "create-1")
        .json(&create)
        .send()
        .await
        .unwrap();
    assert_eq!(again.json::<Value>().await.unwrap(), original);
    let changed = client
        .post(&route)
        .header("cookie", &alice)
        .header("origin", origin)
        .header("idempotency-key", "create-1")
        .json(&json!({"name":"Different","location":create["location"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(changed.status(), 409);
    let other = client
        .post(&route)
        .header("cookie", &alice)
        .header("origin", origin)
        .header("idempotency-key", "create-2")
        .json(&json!({"name":"Same Name","location":{"hostId":"host-a","path":"/different"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(other.status(), 201);
    let other_id = other.json::<Value>().await.unwrap()["projectId"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(other_id, id);
    let collision = client
        .put(format!("{route}/{other_id}/locations"))
        .header("cookie", &alice)
        .header("origin", origin)
        .json(&json!({"hostId":"host-a","path":"/work/one"}))
        .send()
        .await
        .unwrap();
    assert_eq!(collision.status(), 409);
    for path in [
        "relative",
        "/a//b",
        "/a/../b",
        "/a/./b",
        "/a/",
        "/a\u{0001}b",
    ] {
        let r = client
            .put(&locations)
            .header("cookie", &alice)
            .header("origin", origin)
            .json(&json!({"hostId":"host-x","path":path}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 400, "{path:?}");
    }
    let cross = client
        .get(&route)
        .header("cookie", &bob)
        .header("x-principal-id", "alice")
        .send()
        .await
        .unwrap();
    assert_eq!(cross.status(), 403);
    let other_route = format!("{base}/api/v1/tenants/{}/projects", b.as_str());
    let other_list = client
        .get(&other_route)
        .header("cookie", &bob)
        .send()
        .await
        .unwrap();
    assert_eq!(
        other_list.json::<Value>().await.unwrap()["projects"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let bob_create = client
        .post(&other_route)
        .header("cookie", &bob)
        .header("origin", origin)
        .header("idempotency-key", "bob-create")
        .json(&create)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_create.status(), 201);
    let bob_id = bob_create.json::<Value>().await.unwrap()["projectId"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        client
            .put(format!("{route}/{bob_id}/locations"))
            .header("cookie", &alice)
            .header("origin", origin)
            .json(&json!({"hostId":"x","path":"/x"}))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let duplicate_origin = client
        .post(&route)
        .header("cookie", &alice)
        .header("origin", origin)
        .header("origin", origin)
        .header("idempotency-key", "double-origin")
        .json(&create)
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate_origin.status(), 403);
    let invite = client
        .post(format!("{base}/auth/organization/invite-member"))
        .header("cookie", &alice)
        .header("origin", &base)
        .json(&json!({"email":"bob@example.test","role":"member","organizationId":org_a}))
        .send()
        .await
        .unwrap();
    assert_eq!(invite.status(), 200);
    let invitation = invite.json::<Value>().await.unwrap();
    let accepted = client
        .post(format!("{base}/auth/organization/accept-invitation"))
        .header("cookie", &bob)
        .header("origin", &base)
        .json(&json!({"invitationId":invitation["id"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), 200);
    assert_eq!(
        client
            .get(&route)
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
    assert_eq!(removed.status(), 200);
    assert_eq!(
        client
            .get(&route)
            .header("cookie", &bob)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let bad_path = client
        .get(format!("{base}/api/v1/tenants/%FF/projects"))
        .header("cookie", &alice)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_path.status(), 400);
    assert!(
        bad_path
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/plain")
    );
    let content_type = bad_path
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let cache_control = bad_path
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body = bad_path.text().await.unwrap();
    std::fs::write(root.join("project-invalid-path.json"), serde_json::to_vec_pretty(&json!({"status":400,"contentType":content_type,"cacheControl":cache_control,"body":body})).unwrap()).unwrap();
    let mapping = root.join("mapping.sqlite");
    let displaced = root.join("mapping-unavailable.sqlite");
    std::fs::rename(&mapping, &displaced).unwrap();
    let unavailable = client
        .get(&route)
        .header("cookie", &alice)
        .send()
        .await
        .unwrap();
    std::fs::rename(&displaced, &mapping).unwrap();
    assert_eq!(unavailable.status(), 503);
    assert_eq!(unavailable.headers()["cache-control"], "no-store");
    assert_eq!(
        unavailable.json::<Value>().await.unwrap()["error"]["code"],
        "unavailable"
    );
    let absent = client.get(&route).send().await.unwrap();
    assert_eq!(absent.status(), 401);
    let list = client
        .get(&route)
        .header("cookie", &alice)
        .send()
        .await
        .unwrap();
    assert_eq!(list.status(), 200);
    assert_eq!(
        list.json::<Value>().await.unwrap()["projects"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    server.abort();
}
