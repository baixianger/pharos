//! Authenticated GitHub webhook ingress and retained-delivery recovery.
use crate::{
    AppState,
    error::{ApiError, ApiResult},
    services::github,
};
use axum::{Json, body::Bytes, extract::State, http::HeaderMap};
use pharos_api::PharosApiError;
use serde_json::{Value, json};

pub async fn receive_github_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let store = crate::services::chat::store(&state)?;
    let secret = std::env::var("PHAROS_GITHUB_WEBHOOK_SECRET").unwrap_or_default();
    if secret.trim().is_empty() {
        return Err(ApiError::from(PharosApiError::OperationFailed {
            message: "GitHub webhook secret (PHAROS_GITHUB_WEBHOOK_SECRET) is not configured"
                .into(),
        }));
    }
    let sig_header = headers
        .get("x-hub-signature-256")
        .and_then(|v| v.to_str().ok());
    if !github::verify_github_signature(&secret, &body, sig_header) {
        return Err(ApiError::from(PharosApiError::InvalidRequest {
            message: "invalid GitHub webhook signature".into(),
        }));
    }
    let event_name = headers
        .get("x-github-event")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::from(PharosApiError::InvalidRequest {
                message: "missing X-GitHub-Event header".into(),
            })
        })?;
    let delivery_id = headers
        .get("x-github-delivery")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::from(PharosApiError::InvalidRequest {
                message: "missing X-GitHub-Delivery header".into(),
            })
        })?;
    let payload: Value = serde_json::from_slice(&body).map_err(|e| {
        ApiError::from(PharosApiError::InvalidRequest {
            message: format!("invalid GitHub webhook JSON: {e}"),
        })
    })?;
    let repo_id = payload
        .pointer("/repository/id")
        .and_then(|v| {
            v.as_u64()
                .map(|n| n.to_string())
                .or_else(|| v.as_str().map(str::to_string))
        })
        .ok_or_else(|| {
            ApiError::from(PharosApiError::InvalidRequest {
                message: "missing repository.id in GitHub webhook payload".into(),
            })
        })?;
    let github_host = payload
        .pointer("/repository/html_url")
        .and_then(Value::as_str)
        .and_then(|u| u.split("://").nth(1))
        .and_then(|rest| rest.split('/').next())
        .unwrap_or("github.com");

    let payload_raw = std::str::from_utf8(&body).ok();
    let is_new = store
        .record_github_delivery_with_payload(
            delivery_id,
            github_host,
            &repo_id,
            event_name,
            payload_raw,
        )
        .map_err(crate::services::chat::map_chat_error)?;

    let routed = github::dispatch_github_event(
        &state,
        delivery_id,
        github_host,
        &repo_id,
        event_name,
        &payload,
    )
    .await
    .map_err(|message| {
        let _ = store.update_github_delivery_status(delivery_id, "failed", Some(&message));
        ApiError::from(PharosApiError::OperationFailed { message })
    })?;

    Ok(Json(json!({
        "ok": true,
        "duplicate": !is_new && routed.is_empty(),
        "deliveryId": delivery_id,
        "routedChannels": routed,
    })))
}

pub async fn recover_github_webhooks(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let store = crate::services::chat::store(&state)?;
    let pending = store
        .list_recoverable_github_deliveries()
        .map_err(crate::services::chat::map_chat_error)?;
    let mut recovered = Vec::new();
    let mut failed = Vec::new();
    for rec in pending {
        let delivery_id = rec.delivery_id;
        let Ok(payload) = serde_json::from_str::<Value>(&rec.payload_json) else {
            failed.push(json!({ "deliveryId": delivery_id, "error": "invalid stored payload" }));
            continue;
        };
        match github::dispatch_github_event(
            &state,
            &delivery_id,
            &rec.github_host,
            &rec.repo_id,
            &rec.event_name,
            &payload,
        )
        .await
        {
            Ok(routed) => recovered.push(json!({
                "deliveryId": delivery_id,
                "routedChannels": routed,
            })),
            Err(err) => {
                let _ = store.update_github_delivery_status(&delivery_id, "failed", Some(&err));
                failed.push(json!({ "deliveryId": delivery_id, "error": err }));
            }
        }
    }
    Ok(Json(json!({
        "ok": failed.is_empty(),
        "recovered": recovered,
        "failed": failed,
    })))
}
