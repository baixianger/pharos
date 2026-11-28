//! HTTP adapter over [`pharos_agent_session::MemoryEphemeralHub`] (ADR-0019 phase 2).
//!
//! Mounted for loopback / fixture hosts. Principal vs Node bearer authz is enforced
//! by the hub (spawn/cancel = principal; claim/progress/result = node).

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use pharos_agent_session::{
    DispatchEphemeralRequest, EphemeralObjective, EphemeralProgress, EphemeralStatus,
    MemoryEphemeralHub, StructuredReport, execute_claimed_on_hub,
};
use pharos_api::hosted::{DispatchEphemeralRun, EphemeralProgressUpdate, EphemeralRunResult};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Clone)]
pub struct EphemeralRunsState {
    pub hub: MemoryEphemeralHub,
}

pub fn router(state: EphemeralRunsState) -> Router {
    Router::new()
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/ephemeral-runs",
            post(dispatch),
        )
        .route(
            "/api/v1/tenants/{tenant}/channels/{channel}/ephemeral-runs/{run}/cancel",
            post(cancel),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/ephemeral-runs/claim",
            post(claim),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/ephemeral-runs/{run}/progress",
            post(progress),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/ephemeral-runs/{run}/result",
            post(result),
        )
        .route(
            "/api/v1/tenants/{tenant}/nodes/me/ephemeral-runs/{run}/execute-local",
            post(execute_local),
        )
        .with_state(Arc::new(state))
}

fn bearer(h: &HeaderMap) -> Option<String> {
    let value = h.get(header::AUTHORIZATION)?.to_str().ok()?;
    value
        .strip_prefix("Bearer ")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn err(status: StatusCode, code: &str) -> Response {
    (status, Json(json!({"error":{"code":code}}))).into_response()
}

fn map_hub_err(error: pharos_agent_session::AdapterError) -> Response {
    let code = error.code.unwrap_or("unavailable");
    let status = match code {
        "unauthorized" => StatusCode::UNAUTHORIZED,
        "forbidden" => StatusCode::FORBIDDEN,
        "notFound" => StatusCode::NOT_FOUND,
        "conflict" => StatusCode::CONFLICT,
        "invalidRequest" => StatusCode::BAD_REQUEST,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    err(status, code)
}

async fn dispatch(
    State(s): State<Arc<EphemeralRunsState>>,
    Path((tenant, channel)): Path<(String, String)>,
    h: HeaderMap,
    Json(body): Json<DispatchEphemeralRun>,
) -> Response {
    let Some(token) = bearer(&h) else {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    if body.channel_id != channel {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let objective = match EphemeralObjective::parse(&body.objective) {
        Ok(v) => v,
        Err(_) => return err(StatusCode::BAD_REQUEST, "invalidRequest"),
    };
    match s.hub.dispatch(
        &token,
        DispatchEphemeralRequest {
            tenant_id: tenant,
            channel_id: channel,
            thread_id: body.thread_id,
            node_id: body.node_id,
            objective,
        },
    ) {
        Ok(run) => Json(json!({"runId":run.run_id,"state":run.state})).into_response(),
        Err(e) => map_hub_err(e),
    }
}

async fn cancel(
    State(s): State<Arc<EphemeralRunsState>>,
    Path((_tenant, _channel, run)): Path<(String, String, String)>,
    h: HeaderMap,
) -> Response {
    let Some(token) = bearer(&h) else {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    match s.hub.cancel(&token, &run) {
        Ok(run) => Json(json!({"runId":run.run_id,"state":run.state})).into_response(),
        Err(e) => map_hub_err(e),
    }
}

async fn claim(
    State(s): State<Arc<EphemeralRunsState>>,
    Path(_tenant): Path<String>,
    h: HeaderMap,
) -> Response {
    let Some(token) = bearer(&h) else {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    match s.hub.claim(&token) {
        Ok(run) => Json(json!({"run":run})).into_response(),
        Err(e) => map_hub_err(e),
    }
}

async fn progress(
    State(s): State<Arc<EphemeralRunsState>>,
    Path((_tenant, run)): Path<(String, String)>,
    h: HeaderMap,
    Json(body): Json<EphemeralProgressUpdate>,
) -> Response {
    let Some(token) = bearer(&h) else {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    if body.run_id != run {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let status = parse_status(&body.status);
    match s.hub.post_progress(
        &token,
        &run,
        &EphemeralProgress {
            status,
            context_percent: body.context_percent,
            recent_tools: body.recent_tools,
            attempt: body.attempt.max(1),
        },
    ) {
        Ok(msg) => Json(json!({"messageId":msg.id})).into_response(),
        Err(e) => map_hub_err(e),
    }
}

async fn result(
    State(s): State<Arc<EphemeralRunsState>>,
    Path((_tenant, run)): Path<(String, String)>,
    h: HeaderMap,
    Json(body): Json<EphemeralRunResult>,
) -> Response {
    let Some(token) = bearer(&h) else {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    if body.run_id != run {
        return err(StatusCode::BAD_REQUEST, "invalidRequest");
    }
    let report = body
        .report_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<StructuredReport>(raw).ok());
    match s.hub.post_result(
        &token,
        &run,
        report.as_ref(),
        body.attempts.max(1),
        body.detail.as_deref().unwrap_or(""),
        body.delivered,
    ) {
        Ok(msg) => Json(json!({"messageId":msg.id})).into_response(),
        Err(e) => map_hub_err(e),
    }
}

/// Fixture helper: Node claims and executes locally (fake/codex/…) against the hub.
async fn execute_local(
    State(s): State<Arc<EphemeralRunsState>>,
    Path((_tenant, run)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    let Some(token) = bearer(&h) else {
        return err(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    let claimed = match s.hub.claim(&token) {
        Ok(Some(c)) if c.run_id == run => c,
        Ok(Some(_)) => return err(StatusCode::CONFLICT, "conflict"),
        Ok(None) => return err(StatusCode::NOT_FOUND, "notFound"),
        Err(e) => return map_hub_err(e),
    };
    match execute_claimed_on_hub(&s.hub, &token, &claimed) {
        Ok(status) => Json(json!({"status":format!("{status:?}"),"runId":run})).into_response(),
        Err(e) => map_hub_err(e),
    }
}

fn parse_status(raw: &str) -> EphemeralStatus {
    match raw {
        "starting" => EphemeralStatus::Starting,
        "running" => EphemeralStatus::Running,
        "awaiting_approval" => EphemeralStatus::AwaitingApproval,
        "delivered" => EphemeralStatus::Delivered,
        "undelivered" => EphemeralStatus::Undelivered,
        "failed" => EphemeralStatus::Failed,
        "cancelled" => EphemeralStatus::Cancelled,
        _ => EphemeralStatus::Running,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode as HttpStatus};
    use tower::ServiceExt;

    #[tokio::test]
    async fn http_dispatch_claim_execute_posts_thread_messages() {
        let hub = MemoryEphemeralHub::new();
        let principal = hub.issue_principal_token("owner");
        let node = hub.issue_node_token("node-1");
        let app = router(EphemeralRunsState { hub: hub.clone() });
        let objective = json!({
            "pharos":"ephemeral.run",
            "version":1,
            "vendor":"fake",
            "workspace":"/tmp",
            "brief":{"goal":"g","doneCriteria":"d"},
            "memberAgentId":"agent-1"
        })
        .to_string();
        let dispatch = Request::builder()
            .method("POST")
            .uri("/api/v1/tenants/t1/channels/c1/ephemeral-runs")
            .header(header::AUTHORIZATION, format!("Bearer {principal}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"channelId":"c1","threadId":"th1","nodeId":"node-1","objective":objective})
                    .to_string(),
            ))
            .unwrap();
        let response = app.clone().oneshot(dispatch).await.unwrap();
        assert_eq!(response.status(), HttpStatus::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        let run_id = body["runId"].as_str().unwrap().to_owned();

        let exec = Request::builder()
            .method("POST")
            .uri(format!(
                "/api/v1/tenants/t1/nodes/me/ephemeral-runs/{run_id}/execute-local"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {node}"))
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(exec).await.unwrap();
        assert_eq!(response.status(), HttpStatus::OK);
        let messages = hub.thread_messages("th1");
        assert!(messages.iter().any(|m| m.body.contains("Conclusion")));
    }
}
