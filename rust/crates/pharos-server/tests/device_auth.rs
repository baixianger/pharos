#![cfg(feature = "identity")]
#[path = "support/identity.rs"]
mod support;
use axum::Router;
use better_auth::integrations::axum::AxumIntegration;
use pharos_server::identity::authenticate_headers;
use serde_json::json;

#[tokio::test]
async fn device_grant_creates_user_session_and_rejects_replay() {
    let f = support::setup().await;
    let auth = f.auth.clone();
    let app = Router::new()
        .nest("/auth", auth.clone().axum_router())
        .with_state(auth.clone());
    let task = tokio::spawn(async move { axum::serve(f.listener, app).await.unwrap() });
    let cookie = support::signup(&f.client, &f.base, "device@example.test").await;
    let invalid = f
        .client
        .post(format!("{}/auth/device/code", f.base))
        .json(&json!({"client_id":"other"}))
        .send()
        .await
        .unwrap();
    assert!(invalid.status().is_client_error());
    let code = f
        .client
        .post(format!("{}/auth/device/code", f.base))
        .json(&json!({"client_id":"pharos-cli"}))
        .send()
        .await
        .unwrap();
    assert_eq!(code.status(), 200);
    let code: serde_json::Value = code.json().await.unwrap();
    let device_code = code["device_code"].as_str().unwrap();
    let user_code = code["user_code"].as_str().unwrap();
    assert!(
        code["verification_uri"]
            .as_str()
            .unwrap()
            .ends_with("/device")
    );
    let token_body = json!({"grant_type":"urn:ietf:params:oauth:grant-type:device_code", "device_code":device_code,"client_id":"pharos-cli"});
    let pending = f
        .client
        .post(format!("{}/auth/device/token", f.base))
        .json(&token_body)
        .send()
        .await
        .unwrap();
    assert!(pending.status().is_client_error());
    let pending: serde_json::Value = pending.json().await.unwrap();
    assert_eq!(pending["error"], "authorization_pending");
    let slow = f
        .client
        .post(format!("{}/auth/device/token", f.base))
        .json(&token_body)
        .send()
        .await
        .unwrap();
    assert!(slow.status().is_client_error());
    let slow: serde_json::Value = slow.json().await.unwrap();
    assert_eq!(slow["error"], "slow_down");
    let verify = f
        .client
        .get(format!("{}/auth/device", f.base))
        .query(&[("user_code", user_code)])
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(verify.status(), 200);
    let approve = f
        .client
        .post(format!("{}/auth/device/approve", f.base))
        .header(reqwest::header::COOKIE, &cookie)
        .header(reqwest::header::ORIGIN, &f.base)
        .json(&json!({"userCode":user_code}))
        .send()
        .await
        .unwrap();
    assert_eq!(approve.status(), 200);
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    let token = f
        .client
        .post(format!("{}/auth/device/token", f.base))
        .json(&token_body)
        .send()
        .await
        .unwrap();
    assert_eq!(token.status(), 200);
    let token: serde_json::Value = token.json().await.unwrap();
    let access = token["access_token"].as_str().unwrap();
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::AUTHORIZATION,
        format!("Bearer {access}").parse().unwrap(),
    );
    assert!(
        authenticate_headers(&auth, &headers)
            .await
            .unwrap()
            .is_some()
    );
    headers.insert(axum::http::header::COOKIE, cookie.parse().unwrap());
    assert_eq!(
        authenticate_headers(&auth, &headers).await.unwrap_err(),
        axum::http::StatusCode::BAD_REQUEST
    );
    headers.remove(axum::http::header::COOKIE);
    headers.insert(
        axum::http::header::AUTHORIZATION,
        "Bearer phn1_deadbeef".parse().unwrap(),
    );
    assert!(
        authenticate_headers(&auth, &headers)
            .await
            .unwrap()
            .is_none()
    );
    let signed_out = f
        .client
        .post(format!("{}/auth/sign-out", f.base))
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {access}"))
        .header(reqwest::header::ORIGIN, &f.base)
        .send()
        .await
        .unwrap();
    assert_eq!(signed_out.status(), 200);
    headers.insert(
        axum::http::header::AUTHORIZATION,
        format!("Bearer {access}").parse().unwrap(),
    );
    assert!(
        authenticate_headers(&auth, &headers)
            .await
            .unwrap()
            .is_none()
    );
    let replay = f
        .client
        .post(format!("{}/auth/device/token", f.base))
        .json(&token_body)
        .send()
        .await
        .unwrap();
    assert!(replay.status().is_client_error());
    // A separately issued grant can be explicitly denied by its signed-in owner.
    let denied = f
        .client
        .post(format!("{}/auth/device/code", f.base))
        .json(&json!({"client_id":"pharos-cli"}))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), 200);
    let denied: serde_json::Value = denied.json().await.unwrap();
    let denied_code = denied["user_code"].as_str().unwrap();
    let claim = f
        .client
        .get(format!("{}/auth/device", f.base))
        .query(&[("user_code", denied_code)])
        .header(reqwest::header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(claim.status(), 200);
    let decision = f
        .client
        .post(format!("{}/auth/device/deny", f.base))
        .header(reqwest::header::COOKIE, &cookie)
        .header(reqwest::header::ORIGIN, &f.base)
        .json(&json!({"userCode": denied_code}))
        .send()
        .await
        .unwrap();
    assert_eq!(decision.status(), 200);
    let denied_token = f.client.post(format!("{}/auth/device/token", f.base))
        .json(&json!({"grant_type":"urn:ietf:params:oauth:grant-type:device_code", "device_code":denied["device_code"], "client_id":"pharos-cli"})).send().await.unwrap();
    assert!(denied_token.status().is_client_error());
    let denied_token: serde_json::Value = denied_token.json().await.unwrap();
    assert_eq!(denied_token["error"], "access_denied");
    // Force a synthetic grant into the persistent expired state without waiting 30 minutes.
    let expired = f
        .client
        .post(format!("{}/auth/device/code", f.base))
        .json(&json!({"client_id":"pharos-cli"}))
        .send()
        .await
        .unwrap();
    assert_eq!(expired.status(), 200);
    let expired: serde_json::Value = expired.json().await.unwrap();
    let conn = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        conn.execute(
            "UPDATE deviceCode SET expiresAt = '2000-01-01T00:00:00Z' WHERE userCode = ?1",
            [expired["user_code"].as_str().unwrap()]
        )
        .unwrap(),
        1
    );
    drop(conn);
    let expired_token = f.client.post(format!("{}/auth/device/token", f.base))
        .json(&json!({"grant_type":"urn:ietf:params:oauth:grant-type:device_code", "device_code":expired["device_code"], "client_id":"pharos-cli"})).send().await.unwrap();
    assert!(expired_token.status().is_client_error());
    let expired_token: serde_json::Value = expired_token.json().await.unwrap();
    assert_eq!(expired_token["error"], "expired_token");
    task.abort();
}

#[tokio::test]
async fn device_decisions_reject_cross_origin_and_untrusted_users() {
    let f = support::setup().await;
    let app = Router::new()
        .nest("/auth", f.auth.clone().axum_router())
        .with_state(f.auth.clone());
    let task = tokio::spawn(async move { axum::serve(f.listener, app).await.unwrap() });
    let alice = support::signup(&f.client, &f.base, "alice-device@example.test").await;
    let bob = support::signup(&f.client, &f.base, "bob-device@example.test").await;
    let issued = f
        .client
        .post(format!("{}/auth/device/code", f.base))
        .json(&json!({"client_id":"pharos-cli"}))
        .send()
        .await
        .unwrap();
    assert_eq!(issued.status(), 200);
    let issued: serde_json::Value = issued.json().await.unwrap();
    let code = issued["user_code"].as_str().unwrap();
    let claim = f
        .client
        .get(format!("{}/auth/device", f.base))
        .query(&[("user_code", code)])
        .header(reqwest::header::COOKIE, &alice)
        .send()
        .await
        .unwrap();
    assert_eq!(claim.status(), 200);
    let mut evidence = serde_json::Map::new();
    for route in ["approve", "deny"] {
        for (label, cookie, origin) in [
            (
                "evil_origin",
                Some(alice.as_str()),
                Some("https://evil.example.test"),
            ),
            ("missing_origin", Some(alice.as_str()), None),
            ("anonymous", None, Some(f.base.as_str())),
            ("other_user", Some(bob.as_str()), Some(f.base.as_str())),
        ] {
            let mut request = f
                .client
                .post(format!("{}/auth/device/{route}", f.base))
                .json(&json!({"userCode":code}));
            if let Some(cookie) = cookie {
                request = request.header(reqwest::header::COOKIE, cookie);
            }
            if let Some(origin) = origin {
                request = request.header(reqwest::header::ORIGIN, origin);
            }
            let response = request.send().await.unwrap();
            let status = response.status();
            let body: serde_json::Value = response.json().await.unwrap();
            let expected = match label {
                "evil_origin" | "missing_origin" | "other_user" => 403,
                "anonymous" => 401,
                _ => unreachable!(),
            };
            assert_eq!(status.as_u16(), expected, "{route}/{label}");
            if label == "other_user" {
                assert_eq!(body["error"], "access_denied");
            }
            if label == "anonymous" {
                assert_eq!(body["error"], "unauthorized");
            }
            evidence.insert(
                format!("{route}_{label}"),
                json!({"status":status.as_u16(),"error":body.get("error"),"code":body.get("code")}),
            );
        }
    }
    let conn = rusqlite::Connection::open(&f.path).unwrap();
    assert_eq!(
        conn.execute(
            "UPDATE deviceCode SET expiresAt = '2000-01-01T00:00:00Z' WHERE userCode = ?1",
            [code]
        )
        .unwrap(),
        1
    );
    drop(conn);
    for route in ["approve", "deny"] {
        let response = f
            .client
            .post(format!("{}/auth/device/{route}", f.base))
            .header(reqwest::header::COOKIE, &alice)
            .header(reqwest::header::ORIGIN, &f.base)
            .json(&json!({"userCode":code}))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(status.as_u16(), 400);
        assert_eq!(body["error"], "expired_token");
        evidence.insert(
            format!("{route}_expired"),
            json!({"status":status.as_u16(),"error":body["error"]}),
        );
    }
    std::fs::write(
        f.path
            .parent()
            .unwrap()
            .join("device-decision-negative.json"),
        serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .unwrap();
    task.abort();
}
