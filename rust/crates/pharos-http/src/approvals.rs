//! `GET /api/v1/approvals` — current pending HITL approval snapshot.
//!
//! Browsers fetch this on page load / WebSocket reconnect so an approval that
//! arrived before the event subscription is not lost. This route is additive:
//! the existing `GET /api/v1/events` stream and session routes are unchanged.

use axum::Json;
use axum::extract::{Query, State};
use pharos_api::PharosApiError;
use serde::Deserialize;

use crate::error::ApiResult;
use crate::services::PendingApprovalListResponse;
use crate::state::NodeState;

/// Route mounted by [`crate::router::api_router`].
pub const APPROVALS_ROUTE: &str = "/api/v1/approvals";

/// Query string for the snapshot endpoint (`state=pending|resolved`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalsQuery {
    /// Only `pending` is supported today; omitted means `pending`.
    pub state: Option<String>,
    /// Optional session filter (all sessions when omitted).
    pub session_id: Option<String>,
}

/// Serve the durable approval snapshot: `pending` (default) or `resolved`
/// (the read-only answered state, with secret values omitted).
pub async fn list_approvals(
    State(state): State<NodeState>,
    Query(query): Query<ApprovalsQuery>,
) -> ApiResult<Json<PendingApprovalListResponse>> {
    let want_resolved = match query.state.as_deref() {
        None | Some("pending") => false,
        Some("resolved") => true,
        Some(other) => {
            return Err(PharosApiError::InvalidRequest {
                message: format!(
                    "unsupported approvals state {other:?} (expected pending|resolved)"
                ),
            }
            .into());
        }
    };
    let session_id = query.session_id.filter(|value| !value.trim().is_empty());
    let approvals = if want_resolved {
        state.approvals.list_resolved(session_id).await?
    } else {
        state.approvals.list_pending(session_id).await?
    };
    let capabilities = state.sessions.hitl_capabilities().await.unwrap_or_default();
    Ok(Json(PendingApprovalListResponse {
        approvals,
        capabilities: (!capabilities.is_empty()).then_some(capabilities),
    }))
}
