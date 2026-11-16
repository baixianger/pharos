//! HTTP handlers for Thread member read/ack, durable wake deliveries,
//! external agent join, per-thread SuperAgent configuration, and GitHub
//! multi-repo bindings + webhooks.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use pharos_api::PharosApiError;
use pharos_thread::WakeDeliveryState;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{ApiError, ApiResult};
use crate::services::{github, thread_delivery};
use crate::state::AppState;

fn require_thread_store(state: &AppState) -> Result<&pharos_thread::SqliteThreadStore, ApiError> {
    state
        .thread_store
        .as_deref()
        .ok_or_else(|| PharosApiError::OperationFailed {
            message: "durable thread store is not configured in this mode".into(),
        })
        .map_err(ApiError::from)
}

fn map_store_err(err: pharos_thread::ThreadError) -> ApiError {
    let api_err = match err {
        pharos_thread::ThreadError::NotFound(id) => PharosApiError::ThreadNotFound { id },
        pharos_thread::ThreadError::MemberNotFound(id) => PharosApiError::InvalidRequest {
            message: format!("thread member not found: {id}"),
        },
        pharos_thread::ThreadError::InvalidRequest(message) => {
            PharosApiError::InvalidRequest { message }
        }
        other => PharosApiError::OperationFailed {
            message: other.to_string(),
        },
    };
    ApiError::from(api_err)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadMemberMessagesQuery {
    pub since: Option<String>,
    pub limit: Option<u32>,
}

fn verify_member_request_token(
    store: &pharos_thread::SqliteThreadStore,
    headers: &HeaderMap,
    thread_id: &str,
    member_id: &str,
) -> ApiResult<()> {
    if member_id == "human" {
        return require_admin_caller(headers);
    }
    let token = headers
        .get("x-pharos-member-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let valid = !token.is_empty()
        && store
            .verify_member_token(thread_id, member_id, token)
            .unwrap_or(false);
    if !valid {
        return Err(ApiError::Web {
            status: axum::http::StatusCode::FORBIDDEN,
            code: "forbiddenMemberToken",
            message: format!("valid X-Pharos-Member-Token required for member `{member_id}`"),
            field: Some("memberId".to_string()),
        });
    }
    Ok(())
}

pub async fn read_thread_messages_for_member(
    State(state): State<AppState>,
    Path((id, member_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<ReadMemberMessagesQuery>,
) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
    verify_member_request_token(store, &headers, &id, &member_id)?;
    let payload = store
        .cli_read_for_member(&id, &member_id, query.limit, query.since.as_deref())
        .map_err(map_store_err)?;
    Ok(Json(serde_json::to_value(payload).expect("serialize")))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AckMemberMessagesRequest {
    pub up_to_message_id: Option<String>,
}

pub async fn ack_thread_messages_for_member(
    State(state): State<AppState>,
    Path((id, member_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Option<Json<AckMemberMessagesRequest>>,
) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
    verify_member_request_token(store, &headers, &id, &member_id)?;
    let up_to = body.and_then(|b| b.0.up_to_message_id);
    let consumed = store
        .mark_member_messages_consumed(&id, &member_id, up_to.as_deref())
        .map_err(map_store_err)?;
    Ok(Json(json!({
        "ok": true,
        "threadId": id,
        "memberId": member_id,
        "consumed": consumed,
    })))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinThreadMemberRequest {
    pub nick: Option<String>,
    pub kind: Option<String>,
}

pub async fn join_thread_member(
    State(state): State<AppState>,
    Path((id, member_id)): Path<(String, String)>,
    body: Option<Json<JoinThreadMemberRequest>>,
) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
    // Verify thread exists before joining so unknown threads return 404.
    let _ = state.threads.get_thread(&id).await?;
    let nick = body
        .as_ref()
        .and_then(|b| b.nick.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&member_id)
        .to_string();
    let kind = body
        .as_ref()
        .and_then(|b| b.kind.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    // Issue short-lived capability token ONLY for genuinely new members
    // (`allow_existing = false`), preventing external `/join` from hijacking
    // `human` or an already-bound member.
    let member_token = store
        .issue_member_token(&id, &member_id, 3600.0, false)
        .map_err(|err| ApiError::Web {
            status: axum::http::StatusCode::CONFLICT,
            code: "memberAlreadyExists",
            message: err.to_string(),
            field: Some("memberId".to_string()),
        })?;
    store
        .join(&id, &member_id, &nick, kind.as_deref())
        .map_err(map_store_err)?;
    Ok(Json(json!({
        "ok": true,
        "threadId": id,
        "memberId": member_id,
        "nick": nick,
        "memberToken": member_token,
        "expiresInSeconds": 3600,
        "deliveryStatus": "pending_binding",
        "canReceiveDirectPush": false,
    })))
}

pub(crate) fn require_admin_caller(headers: &axum::http::HeaderMap) -> Result<(), ApiError> {
    if headers.contains_key("x-pharos-member-token") {
        return Err(ApiError::Web {
            status: axum::http::StatusCode::FORBIDDEN,
            code: "forbiddenAdminAction",
            message: "member tokens cannot mint or revoke other member tokens".into(),
            field: None,
        });
    }
    let expected = std::env::var("PHAROS_ADMIN_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("PHAROS_WEB_TOKEN")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });
    if let Some(expected) = expected {
        let admin_hdr = headers
            .get("x-pharos-admin-token")
            .and_then(|v| v.to_str().ok())
            .map(str::trim);
        let bearer_hdr = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| {
                let mut parts = v.split_whitespace();
                let scheme = parts.next()?;
                let tok = parts.next()?;
                if parts.next().is_none() && scheme.eq_ignore_ascii_case("bearer") {
                    Some(tok)
                } else {
                    None
                }
            });
        if admin_hdr != Some(expected.as_str()) && bearer_hdr != Some(expected.as_str()) {
            return Err(ApiError::Web {
                status: axum::http::StatusCode::UNAUTHORIZED,
                code: "unauthorizedAdminAction",
                message: "valid admin Bearer or X-Pharos-Admin-Token required".into(),
                field: None,
            });
        }
    }
    Ok(())
}

pub async fn issue_existing_member_token(
    State(state): State<AppState>,
    Path((id, member_id)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
) -> ApiResult<Json<Value>> {
    require_admin_caller(&headers)?;
    let store = require_thread_store(&state)?;
    let _ = state.threads.get_thread(&id).await?;
    let member_token = store
        .issue_member_token(&id, &member_id, 3600.0, true)
        .map_err(map_store_err)?;
    Ok(Json(json!({
        "ok": true,
        "threadId": id,
        "memberId": member_id,
        "memberToken": member_token,
        "expiresInSeconds": 3600,
    })))
}

pub async fn revoke_member_tokens(
    State(state): State<AppState>,
    Path((id, member_id)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
) -> ApiResult<Json<Value>> {
    require_admin_caller(&headers)?;
    let store = require_thread_store(&state)?;
    let revoked = store
        .revoke_member_tokens(&id, &member_id)
        .map_err(map_store_err)?;
    if let Some(ref data_dir) = state.data_dir {
        crate::services::thread_delivery::remove_member_token_file(data_dir, &id, &member_id);
    }
    Ok(Json(json!({
        "ok": true,
        "threadId": id,
        "memberId": member_id,
        "revoked": revoked,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListDeliveriesQuery {
    pub state: Option<String>,
}

pub async fn list_thread_deliveries(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<ListDeliveriesQuery>,
) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
    let filter = match query.state.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(WakeDeliveryState::parse(raw).map_err(map_store_err)?)
        }
        _ => None,
    };
    let rows = store.list_deliveries(&id, filter).map_err(map_store_err)?;
    Ok(Json(serde_json::to_value(rows).expect("serialize")))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconcileDeliveryRequest {
    pub state: String,
    pub error: Option<String>,
}

pub async fn reconcile_thread_delivery(
    State(state): State<AppState>,
    Path((id, message_id, member_id)): Path<(String, String, String)>,
    Json(body): Json<ReconcileDeliveryRequest>,
) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
    let resolution = WakeDeliveryState::parse(&body.state).map_err(map_store_err)?;
    let updated = store
        .reconcile_wake(
            &id,
            &message_id,
            &member_id,
            resolution,
            body.error.as_deref(),
        )
        .map_err(map_store_err)?;
    if !updated {
        return Err(ApiError::from(PharosApiError::InvalidRequest {
            message: "delivery not found or not in uncertain/failed state".into(),
        }));
    }
    if resolution == WakeDeliveryState::Pending
        && let Ok(rows) = store.list_deliveries(&id, Some(WakeDeliveryState::Pending))
        && let Some(del) = rows
            .into_iter()
            .find(|r| r.message_id == message_id && r.member_id == member_id)
    {
        let is_sa = store
            .get_superagent_config(&id)
            .ok()
            .is_some_and(|cfg| cfg.member_id.as_deref() == Some(&member_id));
        let _ = thread_delivery::deliver_single_wake(&state, &del, is_sa).await;
    }
    Ok(Json(json!({
        "ok": true,
        "threadId": id,
        "messageId": message_id,
        "memberId": member_id,
        "state": resolution.as_str(),
    })))
}

pub async fn get_thread_superagent_config(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
    let cfg = store.get_superagent_config(&id).map_err(map_store_err)?;
    Ok(Json(serde_json::to_value(cfg).expect("serialize")))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSuperAgentConfigRequest {
    pub mode: String,
    pub member_id: Option<String>,
    pub session_id: Option<String>,
    pub host_id: Option<String>,
    pub status: Option<String>,
}

pub async fn put_thread_superagent_config(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SetSuperAgentConfigRequest>,
) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
    let status = body.status.as_deref().unwrap_or(match body.mode.as_str() {
        "none" => "unconfigured",
        _ => "connected",
    });
    let cfg = store
        .set_superagent_config(
            &id,
            &body.mode,
            body.member_id.as_deref(),
            body.session_id.as_deref(),
            body.host_id.as_deref(),
            status,
        )
        .map_err(map_store_err)?;
    Ok(Json(serde_json::to_value(cfg).expect("serialize")))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinPromptQuery {
    pub member_id: Option<String>,
    pub base_url: Option<String>,
}

pub async fn get_thread_join_prompt(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<JoinPromptQuery>,
) -> ApiResult<Json<Value>> {
    let _ = state.threads.get_thread(&id).await?;
    let member_id = query
        .member_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("external-agent");
    let prompt = thread_delivery::generate_join_prompt(query.base_url.as_deref(), &id, member_id);
    Ok(Json(json!({
        "threadId": id,
        "memberId": member_id,
        "prompt": prompt,
    })))
}

pub async fn list_thread_github_repos(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
    let repos = store.list_github_repos(&id).map_err(map_store_err)?;
    Ok(Json(serde_json::to_value(repos).expect("serialize")))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BindGitHubRepoRequest {
    pub github_host: Option<String>,
    pub repo_id: String,
    pub full_name: String,
    pub installation_id: Option<String>,
    #[serde(default)]
    pub allowed_events: Vec<String>,
}

pub async fn bind_thread_github_repo(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<BindGitHubRepoRequest>,
) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
    let host = body.github_host.as_deref().unwrap_or("github.com");
    let rec = store
        .bind_github_repo(
            &id,
            host,
            &body.repo_id,
            &body.full_name,
            body.installation_id.as_deref(),
            &body.allowed_events,
        )
        .map_err(map_store_err)?;
    Ok(Json(serde_json::to_value(rec).expect("serialize")))
}

pub async fn unbind_thread_github_repo(
    State(state): State<AppState>,
    Path((id, host, repo_id)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
    let removed = store
        .unbind_github_repo(&id, &host, &repo_id)
        .map_err(map_store_err)?;
    Ok(Json(json!({
        "ok": true,
        "removed": removed,
    })))
}

pub async fn receive_github_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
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
        .map_err(map_store_err)?;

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
        "routedThreads": routed,
    })))
}

pub async fn recover_github_webhooks(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let store = require_thread_store(&state)?;
    let pending = store
        .list_recoverable_github_deliveries()
        .map_err(map_store_err)?;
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
                "routedThreads": routed,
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue};

    #[test]
    fn verify_member_request_token_blocks_forged_human_and_cross_member() {
        let store = pharos_thread::SqliteThreadStore::open_in_memory().unwrap();
        store.join("t1", "human", "Human", Some("human")).unwrap();
        store.join("t1", "m1", "M1", Some("codex")).unwrap();
        store.join("t1", "m2", "M2", Some("codex")).unwrap();
        let m1_token = store.issue_member_token("t1", "m1", 300.0, true).unwrap();

        // Human read/ack requires admin Bearer, never a member token.
        let mut forged_human = HeaderMap::new();
        forged_human.insert(
            "X-Pharos-Member-Token",
            HeaderValue::from_str(&m1_token).unwrap(),
        );
        assert!(verify_member_request_token(&store, &forged_human, "t1", "human").is_err());

        let mut admin_headers = HeaderMap::new();
        admin_headers.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer admin-secret"),
        );
        assert!(verify_member_request_token(&store, &admin_headers, "t1", "human").is_ok());

        // Cross-member m1 token cannot read/ack m2.
        assert!(verify_member_request_token(&store, &forged_human, "t1", "m2").is_err());
        assert!(verify_member_request_token(&store, &forged_human, "t1", "m1").is_ok());
    }
}
