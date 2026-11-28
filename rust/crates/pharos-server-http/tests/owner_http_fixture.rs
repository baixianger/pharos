#![cfg(feature = "superagent-owner-test")]
//! Run only against a fresh, dedicated synthetic PG fixture with measured gates.
use pharos_server::business::owner_http_test_support::SyntheticOwnerFixture;
use pharos_server_http::pg_superagent_owner::postgres_superagent_owner_router;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::{collections::HashSet, path::PathBuf};
use tracing::instrument::WithSubscriber;

fn check_object_schema(schema: &Value, value: &Value) -> bool {
    if schema.get("type").and_then(Value::as_str) == Some("string") {
        let Some(v) = value.as_str() else {
            return false;
        };
        let count = v.chars().count() as u64;
        return schema
            .get("minLength")
            .and_then(Value::as_u64)
            .is_none_or(|n| count >= n)
            && schema
                .get("maxLength")
                .and_then(Value::as_u64)
                .is_none_or(|n| count <= n);
    }
    if schema.get("type").and_then(Value::as_str) == Some("integer") {
        let Some(v) = value.as_i64() else {
            return false;
        };
        return schema
            .get("minimum")
            .and_then(Value::as_i64)
            .is_none_or(|n| v >= n)
            && schema
                .get("maximum")
                .and_then(Value::as_i64)
                .is_none_or(|n| v <= n);
    }
    if schema.get("type").and_then(Value::as_str) != Some("object") {
        return false;
    }
    let Some(object) = value.as_object() else {
        return false;
    };
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return false;
    };
    let Some(required) = schema.get("required").and_then(Value::as_array) else {
        return false;
    };
    if !required
        .iter()
        .all(|k| k.as_str().is_some_and(|k| object.contains_key(k)))
    {
        return false;
    }
    if schema.get("additionalProperties") != Some(&json!(false)) {
        return false;
    }
    object.iter().all(|(key, value)| {
        properties
            .get(key)
            .is_some_and(|s| check_object_schema(s, value))
    })
}
async fn check_response(
    response: reqwest::Response,
    method: &str,
    expected: StatusCode,
    expected_code: Option<&str>,
) -> Result<(), String> {
    if response.status() != expected {
        return Err("unexpected status".into());
    }
    if response
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        != Some("no-store")
    {
        return Err("cache control".into());
    }
    let doc: Value =
        serde_json::from_str(include_str!("owner_openapi_draft.json")).map_err(|_| "draft")?;
    let path = "/api/v1/tenants/{tenant}/channels/{channel}/superagent/subscriptions/{subscription}/{version}";
    let responses = &doc["paths"][path][method]["responses"];
    let code = expected.as_u16().to_string();
    if responses.get(&code).is_none() {
        return Err("undocumented response".into());
    }
    if let Some(error) = expected_code {
        if response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            != Some("application/json")
        {
            return Err("content type".into());
        }
        let body: Value = response.json().await.map_err(|_| "response json")?;
        let schema = &responses[&code]["content"]["application/json"]["schema"];
        if !check_object_schema(schema, &body) || body != json!({"error":{"code":error}}) {
            return Err("response schema".into());
        }
    } else if !response
        .bytes()
        .await
        .map_err(|_| "response body")?
        .is_empty()
    {
        return Err("response body".into());
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires fresh isolated PG18 fixture and independently measured catalogs"]
async fn owner_http_checks_live_authority_and_idempotent_revoke() {
    let path =
        PathBuf::from(std::env::var_os("PHAROS_PG_BUSINESS_CONFIG").expect("fixture config"));
    let f = SyntheticOwnerFixture::open(&path)
        .await
        .expect("fixture unavailable");
    let dispatch = f.trace_dispatch();
    // This integration target contains one ignored test and runs in its own
    // process. A global dispatcher covers Hyper's internally spawned tasks.
    tracing::dispatcher::set_global_default(dispatch.clone()).expect("isolated trace dispatcher");
    let profiles = f.profiles();
    let app = postgres_superagent_owner_router(
        f.authority(),
        profiles.clone(),
        HashSet::from(["https://fixture.invalid".to_owned()]),
    )
    .await
    .expect("router");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listener");
    let addr = listener.local_addr().expect("address");
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let server_dispatch = dispatch.clone();
    let mut server = tokio::spawn(
        async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = stop_rx.await;
                })
                .await
        }
        .with_subscriber(server_dispatch),
    );
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .expect("client");
    let url = |tenant: &str, id: &str| {
        format!(
            "http://{addr}/api/v1/tenants/{tenant}/channels/{}/superagent/subscriptions/{id}/1",
            f.channel()
        )
    };
    let body = json!({"profileId":"fixture-profile","agentPrincipal":f.principal(),"agentMembership":f.member(),"agent":f.agent(),"modelRef":"opencode-go","bindingRevision":1,"maxSteps":3,"maxTools":1,"budgetMs":60000});
    let draft: Value =
        serde_json::from_str(include_str!("owner_openapi_draft.json")).expect("draft");
    let api_path = "/api/v1/tenants/{tenant}/channels/{channel}/superagent/subscriptions/{subscription}/{version}";
    let request_schema =
        &draft["paths"][api_path]["put"]["requestBody"]["content"]["application/json"]["schema"];
    assert!(
        check_object_schema(request_schema, &body),
        "valid request schema"
    );
    let put = |tenant: &str, id: &str, value: Value| {
        client
            .put(url(tenant, id))
            .header("origin", "https://fixture.invalid")
            .header("authorization", f.owner_header())
            .json(&value)
    };
    let result: Result<(), String> = async {
        let r = put(f.tenant_a(), "owner-http-sub", body.clone())
            .send()
            .await
            .map_err(|_| "request")?;
        check_response(r, "put", StatusCode::NO_CONTENT, None).await?;
        let before = f.subscription_snapshot().await.map_err(|_| "snapshot")?;
        let r = put(f.tenant_a(), "owner-http-sub", body.clone())
            .send()
            .await
            .map_err(|_| "request")?;
        check_response(r, "put", StatusCode::CONFLICT, Some("conflict")).await?;
        let r = put(f.tenant_b(), "foreign", body.clone())
            .send()
            .await
            .map_err(|_| "request")?;
        check_response(r, "put", StatusCode::FORBIDDEN, Some("forbidden")).await?;
        let mut unknown = body.clone();
        unknown["profileId"] = json!("unknown-profile");
        let r = put(f.tenant_a(), "unknown", unknown)
            .send()
            .await
            .map_err(|_| "request")?;
        check_response(r, "put", StatusCode::FORBIDDEN, Some("forbidden")).await?;
        for field in ["env", "file", "credentialPath", "credentialRef", "digest"] {
            let mut invalid = body.clone();
            invalid[field] = json!("synthetic-value");
            if check_object_schema(request_schema, &invalid) {
                return Err("request schema accepted credential field".into());
            }
            let r = put(f.tenant_a(), "invalid", invalid)
                .send()
                .await
                .map_err(|_| "request")?;
            check_response(r, "put", StatusCode::BAD_REQUEST, Some("invalidRequest")).await?;
        }
        if f.subscription_snapshot().await.map_err(|_| "snapshot")? != before {
            return Err("negative effects".into());
        }
        if f.subscription_counts().await.map_err(|_| "snapshot")? != (1, 0) {
            return Err("negative effects".into());
        }
        f.set_owner(false).await.map_err(|_| "demotion")?;
        let r = put(f.tenant_a(), "demoted", body.clone())
            .send()
            .await
            .map_err(|_| "request")?;
        let denied = check_response(r, "put", StatusCode::FORBIDDEN, Some("forbidden"))
            .await
            .is_ok();
        f.set_owner(true).await.map_err(|_| "restore")?;
        if f.subscription_snapshot().await.map_err(|_| "snapshot")? != before {
            return Err("demotion effect".into());
        }
        if !denied {
            return Err("demoted owner".into());
        }
        let mut revoked_snapshot = None;
        for _ in 0..2 {
            let r = client
                .delete(url(f.tenant_a(), "owner-http-sub"))
                .header("origin", "https://fixture.invalid")
                .header("authorization", f.owner_header())
                .send()
                .await
                .map_err(|_| "request")?;
            check_response(r, "delete", StatusCode::NO_CONTENT, None).await?;
            let snapshot = f.subscription_snapshot().await.map_err(|_| "snapshot")?;
            if let Some(previous) = revoked_snapshot {
                if previous != snapshot {
                    return Err("repeated revoke effect".into());
                }
            } else {
                revoked_snapshot = Some(snapshot)
            }
        }
        Ok(())
    }
    .with_subscriber(dispatch)
    .await;
    let restored = f.set_owner(true).await.is_ok();
    let _ = stop_tx.send(());
    let stopped = tokio::time::timeout(std::time::Duration::from_secs(10), &mut server).await;
    let drained = matches!(stopped, Ok(Ok(Ok(()))));
    if !drained {
        server.abort();
        let _ = server.await;
    }
    assert!(drained, "owned listener did not drain");
    assert!(restored, "owned fixture role restore failed");
    assert!(f.trace_safe(), "trace guard failed");
    assert!(result.is_ok(), "owner HTTP fixture failed at fixed stage");
}
