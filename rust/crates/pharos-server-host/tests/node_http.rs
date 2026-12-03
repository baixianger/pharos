//! Synthetic TCP test of Device user identity and Node membership revocation.
use axum::http::header;
use ed25519_dalek::{Signer, SigningKey};
use pharos_protocol::node_enrollment::EnrollmentProof;
use pharos_server::bootstrap::{BootstrapOwner, initialize_new, open_ready};
use serde_json::{Value, json};

#[tokio::test]
async fn device_bearer_enrollment_and_membership_revoke() {
    membership_rejoin_case(false).await;
}

#[tokio::test]
async fn device_bearer_denied_while_member_absent_and_after_rejoin() {
    membership_rejoin_case(true).await;
}

async fn membership_rejoin_case(observe_absent: bool) {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = temp.path().join("root");
    let config = pharos_server_host::HostConfig::new("https://pharos.constpi.com").unwrap();
    let secret = "synthetic-test-secret-32-bytes-long";
    let state = initialize_new(
        &root,
        pharos_server_host::auth_config(secret.into(), &config),
        BootstrapOwner {
            email: "alice@example.test",
            name: "Alice",
            password: "SyntheticPassword123!",
            organization_name: "Example",
            organization_slug: "example",
        },
    )
    .await
    .unwrap();
    drop(open_ready(&root).await.unwrap());
    let web = temp.path().join("web");
    std::fs::create_dir(&web).unwrap();
    std::fs::write(web.join("index.html"), "test").unwrap();
    let invitation_db = root.join("invitations.sqlite");
    let root_for_second_tenant = root.clone();
    let lifecycle = pharos_server_host::host_lifecycle::HostLifecycle::from_config(&config);
    let app = pharos_server_host::router(root, web.clone(), secret.into(), config)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let c = reqwest::Client::new();
    async fn signin(c: &reqwest::Client, base: &str, email: &str) -> String {
        let r = c
            .post(format!("{base}/auth/sign-in/email"))
            .header(header::HOST, "pharos.constpi.com")
            .header(header::ORIGIN, "https://pharos.constpi.com")
            .json(&json!({"email":email,"password":"SyntheticPassword123!"}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let set_cookie = r
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(set_cookie.starts_with("__Secure-better-auth.session_token="));
        assert!(
            set_cookie.contains("Secure")
                && set_cookie.contains("HttpOnly")
                && set_cookie.contains("SameSite=Lax")
        );
        r.headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    }
    let alice = signin(&c, &base, "alice@example.test").await;
    let org = state.organization_id.as_deref().unwrap();
    let tenant = state.tenant_id.as_deref().unwrap();
    let invite = c
        .post(format!("{base}/api/v1/tenants/{tenant}/invitations"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"email":"bob@example.test","role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(invite.status(), 200);
    let invitation: Value = invite.json().await.unwrap();
    let token = invitation["acceptLink"]
        .as_str()
        .unwrap()
        .split("#token=")
        .nth(1)
        .unwrap();
    let accept = c
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"token":token,"name":"Bob","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(accept.status(), 200);
    let bob = signin(&c, &base, "bob@example.test").await;
    let second_org = c
        .post(format!("{base}/auth/organization/create"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"name":"Other Tenant","slug":"other-tenant"}))
        .send()
        .await
        .unwrap();
    assert_eq!(second_org.status(), 200);
    let second_org: Value = second_org.json().await.unwrap();
    let second_tenant = open_ready(&root_for_second_tenant)
        .await
        .unwrap()
        .tenants
        .provision(second_org["id"].as_str().unwrap())
        .unwrap();
    let wrong_real_tenant = c
        .get(format!(
            "{base}/api/v1/tenants/{}/invitations",
            second_tenant.as_str()
        ))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &bob)
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_real_tenant.status(), 403);
    let public_signup = c.post(format!("{base}/auth/sign-up/email"))
        .header(header::HOST,"pharos.constpi.com").header(header::ORIGIN,"https://pharos.constpi.com")
        .json(&json!({"email":"attacker@example.test","name":"Attacker","password":"SyntheticPassword123!"})).send().await.unwrap();
    assert_eq!(public_signup.status(), 404);
    let native_invite = c
        .post(format!("{base}/auth/organization/invite-member"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"email":"attacker@example.test","role":"member","organizationId":org}))
        .send()
        .await
        .unwrap();
    assert_eq!(native_invite.status(), 404);
    for operation in [
        "accept-invitation",
        "cancel-invitation",
        "reject-invitation",
    ] {
        let native = c
            .post(format!("{base}/auth/organization/{operation}"))
            .header(header::HOST, "pharos.constpi.com")
            .header(header::COOKIE, &alice)
            .header(header::ORIGIN, "https://pharos.constpi.com")
            .json(&json!({"invitationId":"synthetic"}))
            .send()
            .await
            .unwrap();
        assert_eq!(native.status(), 404);
    }
    let replay = c
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"token":token,"name":"Bob","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), 409);
    assert_eq!(
        replay.json::<Value>().await.unwrap()["error"]["code"],
        "invitationConsumed"
    );
    let member_invite = c
        .post(format!("{base}/api/v1/tenants/{tenant}/invitations"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &bob)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"email":"other@example.test","role":"admin"}))
        .send()
        .await
        .unwrap();
    assert_eq!(member_invite.status(), 403);
    let bad_origin = c
        .post(format!("{base}/api/v1/tenants/{tenant}/invitations"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .header(header::ORIGIN, "https://evil.example")
        .json(&json!({"email":"other@example.test","role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_origin.status(), 403);
    let wrong_tenant = c
        .get(format!("{base}/api/v1/tenants/forged/invitations"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_tenant.status(), 403);
    let extra = c
        .post(format!("{base}/api/v1/tenants/{tenant}/invitations"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"email":"other@example.test","role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(extra.status(), 200);
    let extra: Value = extra.json().await.unwrap();
    let extra_token = extra["acceptLink"]
        .as_str()
        .unwrap()
        .split("#token=")
        .nth(1)
        .unwrap();
    let wrong_actor = c
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &bob)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"token":extra_token}))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_actor.status(), 403);
    assert_eq!(
        wrong_actor.json::<Value>().await.unwrap()["error"]["code"],
        "invitationEmailMismatch"
    );
    let extra_id = extra["invitation"]["id"].as_str().unwrap();
    let revoked = c
        .delete(format!(
            "{base}/api/v1/tenants/{tenant}/invitations/{extra_id}"
        ))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .send()
        .await
        .unwrap();
    assert_eq!(revoked.status(), 200);
    let revoked_accept = c
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"token":extra_token,"name":"Other","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(revoked_accept.status(), 409);
    assert_eq!(
        revoked_accept.json::<Value>().await.unwrap()["error"]["code"],
        "invitationRevoked"
    );
    let exp = c
        .post(format!("{base}/api/v1/tenants/{tenant}/invitations"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"email":"late@example.test","role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(exp.status(), 200);
    let exp: Value = exp.json().await.unwrap();
    let exp_token = exp["acceptLink"]
        .as_str()
        .unwrap()
        .split("#token=")
        .nth(1)
        .unwrap();
    let db = rusqlite::Connection::open(&invitation_db).unwrap();
    db.execute(
        "UPDATE invitations SET expires=0 WHERE id=?1",
        [exp["invitation"]["id"].as_str().unwrap()],
    )
    .unwrap();
    drop(db);
    let expired = c
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"token":exp_token,"name":"Late","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(expired.status(), 409);
    assert_eq!(
        expired.json::<Value>().await.unwrap()["error"]["code"],
        "invitationExpired"
    );
    let unknown = c
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"token":format!("phi1_{}","00".repeat(32))}))
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), 400);
    assert_eq!(
        unknown.json::<Value>().await.unwrap()["error"]["code"],
        "invitationInvalid"
    );
    for (email, concurrent) in [("resume@example.test", false), ("race@example.test", true)] {
        let invite = c
            .post(format!("{base}/api/v1/tenants/{tenant}/invitations"))
            .header(header::HOST, "pharos.constpi.com")
            .header(header::COOKIE, &alice)
            .header(header::ORIGIN, "https://pharos.constpi.com")
            .json(&json!({"email":email,"role":"member"}))
            .send()
            .await
            .unwrap();
        assert_eq!(invite.status(), 200);
        let invite: Value = invite.json().await.unwrap();
        let token = invite["acceptLink"]
            .as_str()
            .unwrap()
            .split("#token=")
            .nth(1)
            .unwrap();
        // Model a process dying after claim and before creating the account.
        pharos_server::identity::invitations::InvitationStore::open(&invitation_db)
            .unwrap()
            .claim(token)
            .unwrap();
        let req = |password| {
            c.post(format!("{base}/api/v1/invitations/accept"))
                .header(header::HOST, "pharos.constpi.com")
                .header(header::ORIGIN, "https://pharos.constpi.com")
                .json(&json!({"token":token,"name":"New user","password":password}))
        };
        if concurrent {
            let (a, b) = tokio::join!(
                req("FirstPassword123!").send(),
                req("SecondPassword123!").send()
            );
            let statuses = [a.unwrap().status(), b.unwrap().status()];
            assert_eq!(statuses.iter().filter(|s| s.as_u16() == 200).count(), 1);
            let db =
                rusqlite::Connection::open(root_for_second_tenant.join("identity.sqlite")).unwrap();
            let count: i64 = db
                .query_row("SELECT count(*) FROM user WHERE email=?1", [email], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(count, 1);
            let login = |password| {
                c.post(format!("{base}/auth/sign-in/email"))
                    .header(header::HOST, "pharos.constpi.com")
                    .header(header::ORIGIN, "https://pharos.constpi.com")
                    .json(&json!({"email":email,"password":password}))
            };
            let (a, b) = tokio::join!(
                login("FirstPassword123!").send(),
                login("SecondPassword123!").send()
            );
            assert_ne!(
                a.unwrap().status().is_success(),
                b.unwrap().status().is_success()
            );
        } else {
            let response = req("SyntheticPassword123!").send().await.unwrap();
            assert_eq!(response.status(), 200);
            assert!(!signin(&c, &base, email).await.is_empty());
        }
    }
    let code = c
        .post(format!("{base}/auth/device/code"))
        .header(header::HOST, "pharos.constpi.com")
        .json(&json!({"client_id":"pharos-cli"}))
        .send()
        .await
        .unwrap();
    assert_eq!(code.status(), 200);
    let code: Value = code.json().await.unwrap();
    let claim = c
        .get(format!("{base}/auth/device"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &bob)
        .query(&[("user_code", code["user_code"].as_str().unwrap())])
        .send()
        .await
        .unwrap();
    assert_eq!(claim.status(), 200);
    let approve = c
        .post(format!("{base}/auth/device/approve"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &bob)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"userCode":code["user_code"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(approve.status(), 200);
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    let token=c.post(format!("{base}/auth/device/token")).header(header::HOST,"pharos.constpi.com").json(&json!({"grant_type":"urn:ietf:params:oauth:grant-type:device_code","device_code":code["device_code"],"client_id":"pharos-cli"})).send().await.unwrap();
    assert_eq!(token.status(), 200);
    let token: Value = token.json().await.unwrap();
    let user_token = token["access_token"].as_str().unwrap();
    let user_me = c
        .get(format!("{base}/api/v1/me"))
        .header(header::HOST, "pharos.constpi.com")
        .bearer_auth(user_token)
        .send()
        .await
        .unwrap();
    assert_eq!(user_me.status(), 200);
    let principal: Value = user_me.json().await.unwrap();
    let mixed = c
        .get(format!("{base}/api/v1/me"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &bob)
        .bearer_auth(user_token)
        .send()
        .await
        .unwrap();
    // The shared human-client boundary rejects mixed credentials before
    // consulting either session. Neither credential may win by precedence.
    assert_eq!(mixed.status(), 401);
    assert_eq!(mixed.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
    let mixed: Value = mixed.json().await.unwrap();
    assert_eq!(mixed["error"]["code"], "unauthorized");
    let user_tenants = c
        .get(format!("{base}/api/v1/tenants"))
        .header(header::HOST, "pharos.constpi.com")
        .bearer_auth(user_token)
        .send()
        .await
        .unwrap();
    assert_eq!(user_tenants.status(), 200);
    let project = c.post(format!("{base}/api/v1/tenants/{tenant}/projects"))
        .header(header::HOST,"pharos.constpi.com").header(header::ORIGIN,"https://pharos.constpi.com").header("idempotency-key","bearer-project")
        .bearer_auth(user_token).json(&json!({"name":"Bearer Project","location":{"hostId":"synthetic-node","path":"/synthetic"}})).send().await.unwrap();
    assert_eq!(project.status(), 201);
    let tenant_base = format!("{base}/api/v1/tenants/{tenant}/nodes");
    let denied_origin = c
        .post(format!("{tenant_base}/challenges"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://attacker.example")
        .bearer_auth(user_token)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(denied_origin.status(), 403);
    let denied_tenant = c
        .post(format!("{base}/api/v1/tenants/forged/nodes/challenges"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .bearer_auth(user_token)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(denied_tenant.status(), 403);
    let challenge = c
        .post(format!("{tenant_base}/challenges"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .bearer_auth(user_token)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(challenge.status(), 200);
    let challenge: Value = challenge.json().await.unwrap();
    let key = SigningKey::from_bytes(&[7; 32]);
    let proof = EnrollmentProof {
        version: 1,
        server_origin: "https://pharos.constpi.com".into(),
        tenant: tenant.into(),
        principal: principal["id"].as_str().unwrap().into(),
        challenge_id: challenge["challengeId"].as_str().unwrap().into(),
        nonce: challenge["nonce"].as_str().unwrap().into(),
        expires_at: challenge["expiresAt"].as_i64().unwrap(),
        local_node_id: "synthetic-node".into(),
        public_key: hex::encode(key.verifying_key().as_bytes()),
    };
    let signature = hex::encode(key.sign(&proof.canonical_bytes().unwrap()).to_bytes());
    let mut altered = proof.clone();
    altered.local_node_id = "forged-node".into();
    let forged = c
        .post(format!("{tenant_base}/enrollments"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .bearer_auth(user_token)
        .json(&json!({"proof":altered,"signature":signature}))
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);
    let enrolled = c
        .post(format!("{tenant_base}/enrollments"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .bearer_auth(user_token)
        .json(&json!({"proof":proof,"signature":signature}))
        .send()
        .await
        .unwrap();
    assert_eq!(enrolled.status(), 200);
    let enrolled: Value = enrolled.json().await.unwrap();
    let machine = enrolled["credential"].as_str().unwrap();
    let node_me = || {
        c.get(format!("{tenant_base}/me"))
            .header(header::HOST, "pharos.constpi.com")
            .bearer_auth(machine)
    };
    assert_eq!(node_me().send().await.unwrap().status(), 200);
    assert_eq!(
        c.get(format!("{base}/api/v1/me"))
            .header(header::HOST, "pharos.constpi.com")
            .bearer_auth(machine)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        node_me()
            .header(header::COOKIE, &bob)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        c.get(format!("{tenant_base}/me"))
            .header(header::HOST, "pharos.constpi.com")
            .bearer_auth(user_token)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let pre_handles = open_ready(&root_for_second_tenant).await.unwrap();
    let tenant_id = pharos_server::TenantId::parse(tenant).unwrap();
    let old_membership = pre_handles.tenants.membership_id(principal["id"].as_str().unwrap(), &tenant_id).await.unwrap();
    assert!(!old_membership.trim().is_empty());
    drop(pre_handles);
    let remove = c
        .post(format!("{base}/auth/organization/remove-member"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"organizationId":org,"memberIdOrEmail":"bob@example.test"}))
        .send()
        .await
        .unwrap();
    assert_eq!(remove.status(), 200);
    if observe_absent {
        let absent = node_me().send().await.unwrap();
        assert_eq!(absent.status(), 403, "removed membership must deny the old Node bearer before rejoin");
    }
    // The false branch preserves the original unseen-removal regression: no
    // Node-token request occurs between removal and rejoin.
    let revoked_challenge = c
        .post(format!("{tenant_base}/challenges"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .bearer_auth(user_token)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(revoked_challenge.status(), 403);

    // Rejoining must not reactivate a credential issued to the removed
    // membership instance.
    let invite = c
        .post(format!("{base}/api/v1/tenants/{tenant}/invitations"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"email":"bob@example.test","role":"member"}))
        .send()
        .await
        .unwrap();
    assert_eq!(invite.status(), 200);
    let invite: Value = invite.json().await.unwrap();
    let token = invite["acceptLink"]
        .as_str()
        .unwrap()
        .split("#token=")
        .nth(1)
        .unwrap();
    let existing_unauth = c
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"token":token,"name":"Bob","password":"DifferentPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(existing_unauth.status(), 401);
    assert_eq!(
        existing_unauth.json::<Value>().await.unwrap()["error"]["code"],
        "invitationAuthenticationRequired"
    );
    let unchanged_password = signin(&c, &base, "bob@example.test").await;
    assert!(!unchanged_password.is_empty());
    // Simulate a crash after admission. Revocation must not claim success,
    // and only the signed-in matching account may resume the invitation.
    let store =
        pharos_server::identity::invitations::InvitationStore::open(&invitation_db).unwrap();
    store.claim(token).unwrap();
    let pending_id = invite["invitation"]["id"].as_str().unwrap();
    let listing = c
        .get(format!("{base}/api/v1/tenants/{tenant}/invitations"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .send()
        .await
        .unwrap();
    assert_eq!(listing.status(), 200);
    let listing: Value = listing.json().await.unwrap();
    assert!(!listing.to_string().contains(token));
    assert!(
        listing["invitations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == pending_id && i["status"] == "accepting")
    );
    let accepting_revoke = c
        .delete(format!(
            "{base}/api/v1/tenants/{tenant}/invitations/{pending_id}"
        ))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .send()
        .await
        .unwrap();
    assert_eq!(accepting_revoke.status(), 409);
    let denial: Value = accepting_revoke.json().await.unwrap();
    assert_eq!(denial["error"]["code"], "invitationAcceptanceInProgress");
    let anonymous_resume = c
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"token":token,"name":"Bob","password":"SyntheticPassword123!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous_resume.status(), 401);
    assert_eq!(
        anonymous_resume.json::<Value>().await.unwrap()["error"]["code"],
        "invitationAuthenticationRequired"
    );
    let accept = c
        .post(format!("{base}/api/v1/invitations/accept"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &bob)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"token":token}))
        .send()
        .await
        .unwrap();
    assert_eq!(accept.status(), 200);
    let post_handles = open_ready(&root_for_second_tenant).await.unwrap();
    let new_membership = post_handles.tenants.membership_id(principal["id"].as_str().unwrap(), &tenant_id).await.unwrap();
    assert!(!new_membership.trim().is_empty());
    assert_ne!(old_membership, new_membership, "rejoin must issue a distinct membership instance");
    drop(post_handles);
    assert_eq!(node_me().send().await.unwrap().status(), 403);
    for path in [
        root_for_second_tenant.join("identity.sqlite"),
        invitation_db.clone(),
    ] {
        for suffix in ["", "-wal"] {
            let mut name = path.as_os_str().to_os_string();
            name.push(suffix);
            let path = std::path::PathBuf::from(name);
            if path.exists() {
                let bytes = std::fs::read(path).unwrap();
                assert!(
                    !bytes
                        .windows("SyntheticPassword123!".len())
                        .any(|w| w == b"SyntheticPassword123!")
                );
                assert!(!bytes.windows(token.len()).any(|w| w == token.as_bytes()));
            }
        }
    }

    // Transfer ownership through the supported framework endpoint, then remove
    // the bootstrap owner. Persistent store readiness must survive that change.
    use pharos_server::tenant_access::MembershipAuthority;
    let handles = open_ready(&root_for_second_tenant).await.unwrap();
    let membership = pharos_server::identity::IdentityMembership::new(&handles.identity);
    let bob_member = membership
        .membership_id(principal["id"].as_str().unwrap(), org)
        .await
        .unwrap()
        .unwrap();
    let promote = c
        .post(format!("{base}/auth/organization/update-member-role"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &alice)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"organizationId":org,"memberId":bob_member,"role":"owner"}))
        .send()
        .await
        .unwrap();
    assert_eq!(promote.status(), 200);
    let remove_owner = c
        .post(format!("{base}/auth/organization/remove-member"))
        .header(header::HOST, "pharos.constpi.com")
        .header(header::COOKIE, &bob)
        .header(header::ORIGIN, "https://pharos.constpi.com")
        .json(&json!({"organizationId":org,"memberIdOrEmail":"alice@example.test"}))
        .send()
        .await
        .unwrap();
    assert_eq!(remove_owner.status(), 200);
    let readiness = c
        .get(format!("{base}/ready"))
        .header(header::HOST, "pharos.constpi.com")
        .send()
        .await
        .unwrap();
    assert_eq!(readiness.status(), 200);

    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
    lifecycle.cancel_and_wait().await.unwrap();

    // Same persisted root, new one-shot HostConfig and new production router;
    // this is an in-process reconstruction, not a child-process restart.
    let reopened = open_ready(&root_for_second_tenant).await.unwrap();
    drop(reopened);
    let restarted_config = pharos_server_host::HostConfig::new("https://pharos.constpi.com").unwrap();
    let restarted_lifecycle = pharos_server_host::host_lifecycle::HostLifecycle::from_config(&restarted_config);
    let restarted_app = pharos_server_host::router(root_for_second_tenant.clone(), web, secret.into(), restarted_config).await.unwrap();
    let restarted_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let restarted_base = format!("http://{}", restarted_listener.local_addr().unwrap());
    let restarted_server = tokio::spawn(async move { axum::serve(restarted_listener, restarted_app).await.unwrap() });
    assert_eq!(c.get(format!("{restarted_base}/ready")).header(header::HOST, "pharos.constpi.com").send().await.unwrap().status(), 200);
    let projects = format!("{restarted_base}/api/v1/tenants/{tenant}/projects");
    assert_eq!(c.get(&projects).header(header::HOST, "pharos.constpi.com").header(header::COOKIE, &bob).send().await.unwrap().status(), 200);
    assert_eq!(c.get(&projects).header(header::HOST, "pharos.constpi.com").header(header::COOKIE, &alice).send().await.unwrap().status(), 403);
    restarted_server.abort();
    assert!(restarted_server.await.unwrap_err().is_cancelled());
    restarted_lifecycle.cancel_and_wait().await.unwrap();
}
