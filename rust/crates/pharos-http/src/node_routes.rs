//! Local-owner observations for the Node router; no remote fallback or chat.
use crate::{
    error::{ApiError, ApiResult},
    hosts::{
        AgentsQuery, MachineReadState, OwnerInventoryQuery, read_machine_projects, read_machine_sessions,
        read_machine_usage, read_owner_inventory_page,
    },
    state::NodeState,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::{get, post},
};
use pharos_api::{
    HostDescriptor, MachineProjectsSnapshot, MachineSessionsResponse, MachineUsageSnapshot,
};
use serde_json::{Value, json};

pub fn routes() -> Router<NodeState> {
    Router::new()
        .route("/api/v1/machines/discovery", post(discovery_unsupported))
        .route("/api/v1/hosts", get(list_hosts))
        .route("/api/v1/hosts/{hostId}", get(get_host))
        .route(
            "/api/v1/machines/{hostId}/sessions",
            get(list_machine_sessions),
        )
        .route("/api/v1/machines/{hostId}/usage", get(get_machine_usage))
        .route(
            "/api/v1/machines/{hostId}/projects",
            get(get_machine_projects),
        )
}
fn local_owner(state: &NodeState, id: &str) -> ApiResult<HostDescriptor> {
    let owner = state.hosts.get_host(id)?;
    if !owner.is_this_host {
        return Err(ApiError::host_not_found(id));
    }
    Ok(owner)
}
fn machine_state(state: &NodeState) -> MachineReadState {
    MachineReadState {
        hosts: state.hosts.clone(),
        sessions: state.sessions.clone(),
    }
}
async fn list_hosts(State(state): State<NodeState>) -> ApiResult<Json<Value>> {
    let hosts: Vec<_> = state
        .hosts
        .list_hosts()
        .into_iter()
        .filter(|h| h.is_this_host)
        .collect();
    Ok(Json(json!({"hosts": hosts})))
}
async fn get_host(
    State(state): State<NodeState>,
    Path(id): Path<String>,
) -> ApiResult<Json<HostDescriptor>> {
    Ok(Json(local_owner(&state, &id)?))
}
async fn list_machine_sessions(
    State(state): State<NodeState>,
    Path(id): Path<String>,
    Query(query): Query<OwnerInventoryQuery>,
) -> ApiResult<Json<Value>> {
    let owner = local_owner(&state, &id)?;
    if query.archived.is_none() && query.limit.is_none() && query.cursor.is_none() {
        let inventory: MachineSessionsResponse =
            read_machine_sessions(machine_state(&state), &owner.host_id).await?;
        Ok(Json(
            serde_json::to_value(inventory).map_err(|e| ApiError::backend_error(e.to_string()))?,
        ))
    } else {
        let page = read_owner_inventory_page(machine_state(&state), owner, query).await?;
        Ok(Json(
            serde_json::to_value(page).map_err(|e| ApiError::backend_error(e.to_string()))?,
        ))
    }
}
async fn get_machine_usage(
    State(state): State<NodeState>,
    Path(id): Path<String>,
    Query(query): Query<AgentsQuery>,
) -> ApiResult<Json<MachineUsageSnapshot>> {
    let owner = local_owner(&state, &id)?;
    let refresh = matches!(query.refresh.as_deref(), Some("1" | "true" | "yes"));
    Ok(Json(
        read_machine_usage(machine_state(&state), &owner.host_id, refresh).await?,
    ))
}

async fn get_machine_projects(
    State(state): State<NodeState>,
    Path(id): Path<String>,
) -> ApiResult<Json<MachineProjectsSnapshot>> {
    let owner = local_owner(&state, &id)?;
    Ok(Json(
        read_machine_projects(machine_state(&state), &owner.host_id).await?,
    ))
}

async fn discovery_unsupported(_body: axum::body::Bytes) -> ApiResult<Json<Value>> {
    // Drain the bounded request body before rejecting it. Closing with unread
    // bytes can reset the connection before the CLI receives the API error.
    Err(ApiError::from_capability_error(
        crate::services::unsupported_operation(
            "machineDiscovery",
            "Node-only mode does not support machine discovery",
        ),
    ))
}
