#![cfg(feature = "identity")]
#[path = "support/identity.rs"]
mod support;
use axum::Router;
use better_auth::integrations::axum::AxumIntegration;

#[tokio::test]
async fn real_http_signup_and_session_on_sqlite() {
    let fixture = support::setup().await;
    let app = Router::new()
        .nest("/auth", fixture.auth.clone().axum_router())
        .with_state(fixture.auth);
    let server = tokio::spawn(async move { axum::serve(fixture.listener, app).await.unwrap() });
    let cookie = support::signup(&fixture.client, &fixture.base, "person@example.test").await;
    let response = fixture
        .client
        .get(format!("{}/auth/get-session", fixture.base))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200, "session lookup failed");
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["user"]["email"], "person@example.test");
    let response = fixture
        .client
        .post(format!("{}/auth/sign-out", fixture.base))
        .header(reqwest::header::COOKIE, &cookie)
        .header(reqwest::header::ORIGIN, &fixture.base)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200, "sign-out failed");
    let response = fixture
        .client
        .get(format!("{}/auth/get-session", fixture.base))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    let body: serde_json::Value = response.json().await.unwrap();
    assert!(body.is_null(), "revoked session must not resolve");
    server.abort();
}

#[tokio::test]
async fn login_and_restart_preserve_then_revoke_session() {
    let fixture = support::setup().await;
    let addr = fixture.listener.local_addr().unwrap();
    let app = Router::new()
        .nest("/auth", fixture.auth.clone().axum_router())
        .with_state(fixture.auth);
    let server = tokio::spawn(async move { axum::serve(fixture.listener, app).await.unwrap() });
    let _signup_cookie =
        support::signup(&fixture.client, &fixture.base, "login@example.test").await;
    let bad = fixture.client.post(format!("{}/auth/sign-in/email", fixture.base))
        .json(&serde_json::json!({"email":"login@example.test","password":"IncorrectSyntheticPassword"}))
        .send().await.unwrap();
    let bad_status = bad.status();
    let bad_body: serde_json::Value = bad.json().await.unwrap();
    std::fs::write(
        fixture.path.parent().unwrap().join("login-negative.json"),
        serde_json::to_vec_pretty(
            &serde_json::json!({"status":bad_status.as_u16(), "code":bad_body.get("code")}),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(bad_status, reqwest::StatusCode::UNAUTHORIZED);
    assert_eq!(bad_body["code"], "INVALID_EMAIL_OR_PASSWORD");
    let good = fixture.client.post(format!("{}/auth/sign-in/email", fixture.base))
        .json(&serde_json::json!({"email":"login@example.test","password":"LongSyntheticPassword123!"}))
        .send().await.unwrap();
    assert_eq!(good.status(), 200, "correct password must succeed");
    let set_cookie = good
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();
    let mut parts = set_cookie.split(';');
    let cookie_name = parts.next().unwrap().split('=').next().unwrap();
    let attributes: Vec<&str> = parts.map(str::trim).collect();
    let safe_cookie = serde_json::json!({"name": cookie_name, "attributes": attributes});
    std::fs::write(
        fixture
            .path
            .parent()
            .unwrap()
            .join("cookie-attributes.json"),
        serde_json::to_vec_pretty(&safe_cookie).unwrap(),
    )
    .unwrap();
    let cookie = set_cookie.split(';').next().unwrap().to_owned();
    let forged = format!("{cookie_name}=forged");
    for cookie_header in [None, Some(forged.as_str())] {
        let mut request = fixture
            .client
            .get(format!("{}/auth/get-session", fixture.base));
        if let Some(value) = cookie_header {
            request = request.header(reqwest::header::COOKIE, value);
        }
        let body: serde_json::Value = request.send().await.unwrap().json().await.unwrap();
        assert!(body.is_null(), "missing or forged cookie must not resolve");
    }
    server.abort();
    let _ = server.await;
    fixture.database.close().await.unwrap();
    let store = pharos_server::identity::IdentityStore::open(&fixture.path)
        .await
        .unwrap();
    let mut options = better_auth::seaorm::sea_orm::ConnectOptions::new(format!(
        "sqlite://{}?mode=rw",
        fixture.path.display()
    ));
    options.sqlx_logging(false);
    let database = better_auth::seaorm::sea_orm::Database::connect(options)
        .await
        .unwrap();
    let store = pharos_server::identity::CheckedIdentity::from(store);
    let auth = pharos_server::identity::build_auth(support::test_config(&fixture.base), &store)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    let app = Router::new()
        .nest("/auth", auth.clone().axum_router())
        .with_state(auth);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let response = fixture
        .client
        .get(format!("{}/auth/get-session", fixture.base))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(
        body["user"]["email"], "login@example.test",
        "session must survive reopening"
    );
    let response = fixture
        .client
        .post(format!("{}/auth/sign-out", fixture.base))
        .header(reqwest::header::COOKIE, &cookie)
        .header(reqwest::header::ORIGIN, &fixture.base)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200, "logout after reopening failed");
    let response = fixture
        .client
        .get(format!("{}/auth/get-session", fixture.base))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    let body: serde_json::Value = response.json().await.unwrap();
    assert!(body.is_null(), "logout must invalidate the original cookie");
    server.abort();
    let _ = server.await;
    database.close().await.unwrap();
    let store = pharos_server::identity::CheckedIdentity::from(
        pharos_server::identity::IdentityStore::open(&fixture.path)
            .await
            .unwrap(),
    );
    let auth = pharos_server::identity::build_auth(support::test_config(&fixture.base), &store)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    let app = Router::new()
        .nest("/auth", auth.clone().axum_router())
        .with_state(auth);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let response = fixture
        .client
        .get(format!("{}/auth/get-session", fixture.base))
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    let body: serde_json::Value = response.json().await.unwrap();
    assert!(
        body.is_null(),
        "logout must remain effective after reopening"
    );
    server.abort();
}

#[tokio::test]
async fn organization_roles_and_live_membership() {
    use pharos_server::tenant_access::MembershipAuthority;
    let fixture = support::setup().await;
    let authority = pharos_server::identity::IdentityMembership::new(&fixture.store);
    let app = Router::new()
        .nest("/auth", fixture.auth.clone().axum_router())
        .with_state(fixture.auth);
    let server = tokio::spawn(async move { axum::serve(fixture.listener, app).await.unwrap() });
    let owner = support::signup(&fixture.client, &fixture.base, "owner@example.test").await;
    let member = support::signup(&fixture.client, &fixture.base, "member@example.test").await;
    let member_session: serde_json::Value = fixture
        .client
        .get(format!("{}/auth/get-session", fixture.base))
        .header(reqwest::header::COOKIE, &member)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let member_user = member_session["user"]["id"].as_str().unwrap();
    let org: serde_json::Value = post_json(
        &fixture.client,
        &fixture.base,
        &owner,
        "/organization/create",
        serde_json::json!({"name":"First", "slug":"first"}),
    )
    .await;
    let org_id = org["id"].as_str().unwrap();
    assert!(!authority.is_member(member_user, org_id).await.unwrap());
    let invitation = post_json(&fixture.client, &fixture.base, &owner, "/organization/invite-member", serde_json::json!({"organizationId":org_id, "email":"member@example.test", "role":"member"})).await;
    let invitation_id = invitation["id"].as_str().unwrap();
    let accepted = post_json(
        &fixture.client,
        &fixture.base,
        &member,
        "/organization/accept-invitation",
        serde_json::json!({"invitationId":invitation_id}),
    )
    .await;
    let member_id = accepted["member"]["id"].as_str().unwrap();
    assert!(authority.is_member(member_user, org_id).await.unwrap());
    assert!(
        authority
            .organizations_for(member_user)
            .await
            .unwrap()
            .iter()
            .any(|id| id == org_id)
    );
    let denied = fixture
        .client
        .post(format!(
            "{}/auth/organization/update-member-role",
            fixture.base
        ))
        .header(reqwest::header::COOKIE, &member)
        .header(reqwest::header::ORIGIN, &fixture.base)
        .json(&serde_json::json!({"organizationId":org_id, "memberId":member_id, "role":"admin"}))
        .send()
        .await
        .unwrap();
    let denied_status = denied.status();
    let denied_body: serde_json::Value = denied.json().await.unwrap();
    std::fs::write(
        fixture.path.parent().unwrap().join("role-negative.json"),
        serde_json::to_vec_pretty(
            &serde_json::json!({"status":denied_status.as_u16(), "code":denied_body.get("code")}),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(denied_status, reqwest::StatusCode::FORBIDDEN);
    assert_eq!(
        denied_body["code"],
        "YOU_ARE_NOT_ALLOWED_TO_UPDATE_THIS_MEMBER"
    );
    let updated = post_json(
        &fixture.client,
        &fixture.base,
        &owner,
        "/organization/update-member-role",
        serde_json::json!({"organizationId":org_id, "memberId":member_id, "role":"admin"}),
    )
    .await;
    assert_eq!(updated["role"], "admin");
    let _team = post_json(
        &fixture.client,
        &fixture.base,
        &owner,
        "/organization/create-team",
        serde_json::json!({"organizationId":org_id, "name":"Team"}),
    )
    .await;
    post_json(
        &fixture.client,
        &fixture.base,
        &owner,
        "/organization/remove-member",
        serde_json::json!({"organizationId":org_id, "memberIdOrEmail":member_id}),
    )
    .await;
    assert!(!authority.is_member(member_user, org_id).await.unwrap());
    assert!(
        !authority
            .organizations_for(member_user)
            .await
            .unwrap()
            .iter()
            .any(|id| id == org_id)
    );
    server.abort();
}

async fn post_json(
    client: &reqwest::Client,
    base: &str,
    cookie: &str,
    route: &str,
    body: serde_json::Value,
) -> serde_json::Value {
    let response = client
        .post(format!("{base}/auth{route}"))
        .header(reqwest::header::COOKIE, cookie)
        .header(reqwest::header::ORIGIN, base)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200, "{route} failed");
    response.json().await.unwrap()
}

#[tokio::test]
async fn single_and_all_sessions_revoke() {
    let fixture = support::setup().await;
    let app = Router::new()
        .nest("/auth", fixture.auth.clone().axum_router())
        .with_state(fixture.auth);
    let server = tokio::spawn(async move { axum::serve(fixture.listener, app).await.unwrap() });
    let first = support::signup(&fixture.client, &fixture.base, "sessions@example.test").await;
    let response = fixture.client.post(format!("{}/auth/sign-in/email", fixture.base))
        .json(&serde_json::json!({"email":"sessions@example.test","password":"LongSyntheticPassword123!"}))
        .send().await.unwrap();
    assert_eq!(response.status(), 200);
    let second = response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let first_session: serde_json::Value = fixture
        .client
        .get(format!("{}/auth/get-session", fixture.base))
        .header(reqwest::header::COOKIE, &first)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let first_token = first_session["session"]["token"].as_str().unwrap();
    post_json(
        &fixture.client,
        &fixture.base,
        &second,
        "/revoke-session",
        serde_json::json!({"token":first_token}),
    )
    .await;
    let first_after: serde_json::Value = fixture
        .client
        .get(format!("{}/auth/get-session", fixture.base))
        .header(reqwest::header::COOKIE, &first)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(first_after.is_null());
    let second_before: serde_json::Value = fixture
        .client
        .get(format!("{}/auth/get-session", fixture.base))
        .header(reqwest::header::COOKIE, &second)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(second_before["user"]["email"], "sessions@example.test");
    post_json(
        &fixture.client,
        &fixture.base,
        &second,
        "/revoke-sessions",
        serde_json::json!({}),
    )
    .await;
    let second_after: serde_json::Value = fixture
        .client
        .get(format!("{}/auth/get-session", fixture.base))
        .header(reqwest::header::COOKIE, &second)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(second_after.is_null());
    server.abort();
}
