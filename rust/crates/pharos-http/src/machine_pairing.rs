//! Owner configuration operations, serialized with the live mesh generation.
use super::*;
use pharos_mesh::{TrustAcceptance, TrustInvitation};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PairingContact {
    pub endpoint_id: String,
    pub endpoint_addr: pharos_mesh::EndpointAddr,
    #[serde(default)]
    pub tcp_address: Option<pharos_mesh::TcpPeerAddress>,
}
impl PairingContact {
    fn dial(&self, expected: &str) -> ApiResult<PeerDial> {
        if self.endpoint_id != expected {
            return Err(ApiError::invalid_request(
                "contact targets another paired endpoint",
            ));
        }
        let dial = PeerDial {
            endpoint_id: self
                .endpoint_id
                .parse()
                .map_err(|_| ApiError::invalid_request("invalid contact endpoint"))?,
            addr: Some(self.endpoint_addr.clone()),
            tcp_address: self.tcp_address.clone(),
        };
        dial.validated_addr()
            .map_err(|_| ApiError::invalid_request("contact address targets another endpoint"))?;
        if let Some(tcp) = &dial.tcp_address {
            tcp.validate()
                .map_err(|_| ApiError::invalid_request("invalid contact TCP address"))?;
        }
        Ok(dial)
    }
}
/// Admission was durably returned by Core. Runtime activation is separate and
/// never means peer connectivity or Chat/Thread permission.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingChange<T: Serialize> {
    pub admission: T,
    pub contact: PairingContact,
    pub runtime: MachineMeshStatus,
    pub activation_error: Option<&'static str>,
}
/// Explicit address selection for an already paired owner. This never retries
/// a request or changes identity, membership, roles or Chat permissions.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "lowercase", deny_unknown_fields)]
pub enum PeerRoute {
    Iroh {},
    Tcp { host: String, port: u16 },
}
impl PeerRoute {
    fn address(&self) -> ApiResult<Option<pharos_mesh::TcpPeerAddress>> {
        match self {
            Self::Iroh {} => Ok(None),
            Self::Tcp { host, port } => {
                let address = pharos_mesh::TcpPeerAddress {
                    host: host.clone(),
                    port: *port,
                };
                address
                    .validate()
                    .map_err(|_| ApiError::invalid_request("invalid paired TCP address"))?;
                Ok(Some(address))
            }
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerRouteStatus {
    pub machine_id: String,
    pub endpoint_id: String,
    pub route: PeerRoute,
    pub runtime: MachineMeshStatus,
    pub activation_error: Option<&'static str>,
}
impl MachineMeshController {
    fn paired_route(&self, machine: &str) -> ApiResult<(pharos_mesh::MeshPeerRecord, PeerDial)> {
        if machine.is_empty() || machine.len() > 256 || machine.chars().any(char::is_control) {
            return Err(ApiError::invalid_request("invalid paired owner"));
        }
        let identity = pharos_mesh::load_identity(&self.mesh_dir)
            .map_err(|_| ApiError::backend_error("machine identity unavailable"))?;
        let peers = pharos_mesh::load_peers(&self.mesh_dir)
            .map_err(|_| ApiError::backend_error("paired directory unavailable"))?;
        let dials = peer_dials(&identity, &peers)?;
        peers
            .into_iter()
            .zip(dials)
            .find(|(peer, _)| peer.device_id == machine)
            .ok_or_else(|| ApiError::invalid_request("route requires an existing paired owner"))
    }
    pub async fn peer_route(&self, machine: &str) -> ApiResult<PeerRouteStatus> {
        let runtime = self.runtime.lock().await;
        let (peer, _) = self.paired_route(machine)?;
        Ok(PeerRouteStatus {
            machine_id: peer.device_id,
            endpoint_id: peer.endpoint_id,
            route: peer
                .tcp_address
                .map(|a| PeerRoute::Tcp {
                    host: a.host,
                    port: a.port,
                })
                .unwrap_or(PeerRoute::Iroh {}),
            runtime: Self::status_of(&runtime),
            activation_error: None,
        })
    }
    pub async fn set_peer_route(
        self: &Arc<Self>,
        machine: String,
        route: PeerRoute,
    ) -> ApiResult<PeerRouteStatus> {
        let tcp = route.address()?;
        let controller = self.clone();
        tokio::spawn(async move {
            let mut runtime = controller.runtime.lock().await;
            if runtime.closed {
                return Err(ApiError::backend_error("machine mesh controller is closed"));
            }
            let (peer, mut dial) = controller.paired_route(&machine)?;
            dial.tcp_address = tcp;
            controller.prepare_change(&mut runtime).await?;
            let directory = controller.mesh_dir.clone();
            let endpoint_id = peer.endpoint_id.clone();
            tokio::task::spawn_blocking(move || {
                pharos_mesh::update_peer_contact(&directory, &peer.device_id, &peer.roles, &dial)
            })
            .await
            .map_err(|_| {
                ApiError::backend_error(
                    "route outcome unverified; inspect paired route before retrying",
                )
            })?
            .map_err(|_| {
                ApiError::invalid_request(
                    "paired authority changed or route publication failed; inspect configuration",
                )
            })?;
            let activation_error = controller
                .activate_locked(&mut runtime)
                .await
                .err()
                .map(|_| "route persisted; activation failed; reconcile explicitly");
            Ok(PeerRouteStatus {
                machine_id: machine,
                endpoint_id,
                route,
                runtime: Self::status_of(&runtime),
                activation_error,
            })
        })
        .await
        .map_err(|_| {
            ApiError::backend_error(
                "route outcome unverified; inspect paired route before retrying",
            )
        })?
    }
    // The accepted operation owns the serialization lock even if the HTTP
    // client disconnects. Dropping its waiter never cancels a durable Core write.
    pub async fn issue_invitation(
        self: &Arc<Self>,
        roles: Vec<String>,
        lifetime_ms: i64,
    ) -> ApiResult<TrustInvitation> {
        let controller = self.clone();
        tokio::spawn(async move { controller.issue_invitation_inner(roles, lifetime_ms).await })
            .await
            .map_err(|_| ApiError::backend_error("invitation outcome unverified; inspect status"))?
    }
    pub async fn join_invitation(
        self: &Arc<Self>,
        invitation: TrustInvitation,
        roles: Vec<String>,
    ) -> ApiResult<PairingChange<pharos_mesh::PairingJoinOutcome>> {
        let controller = self.clone();
        tokio::spawn(async move { controller.join_invitation_inner(invitation, roles).await })
            .await
            .map_err(|_| {
                ApiError::backend_error(
                    "pairing outcome unverified; inspect status before retrying",
                )
            })?
    }
    pub async fn publish_acceptance(
        self: &Arc<Self>,
        invitation: TrustInvitation,
        acceptance: TrustAcceptance,
        contact: Option<PairingContact>,
    ) -> ApiResult<PairingChange<pharos_mesh::PairingReceipt>> {
        let controller = self.clone();
        tokio::spawn(async move {
            controller
                .publish_acceptance_inner(invitation, acceptance, contact)
                .await
        })
        .await
        .map_err(|_| {
            ApiError::backend_error("pairing outcome unverified; inspect status before retrying")
        })?
    }
    fn contact(handle: &ReplicaHandle) -> PairingContact {
        PairingContact {
            endpoint_id: handle.endpoint_id_string(),
            endpoint_addr: handle.endpoint_addr(),
            tcp_address: None,
        }
    }
    async fn prepare_change(&self, runtime: &mut MeshRuntime) -> ApiResult<Arc<ReplicaHandle>> {
        if runtime.closed {
            return Err(ApiError::backend_error("machine mesh controller is closed"));
        }
        let handle = match &runtime.handle {
            Some(handle) => handle.clone(),
            None => self.activate_locked(runtime).await?,
        };
        runtime.active = false;
        handle.suspend_authority().await.map_err(mesh_error)?;
        Ok(handle)
    }
    /// Returned invitation contains a nonce: callers must write a private file.
    async fn issue_invitation_inner(
        &self,
        roles: Vec<String>,
        lifetime_ms: i64,
    ) -> ApiResult<TrustInvitation> {
        if !(1_000..=86_400_000).contains(&lifetime_ms) {
            return Err(ApiError::invalid_request(
                "invitation lifetime must be between one second and one day",
            ));
        }
        let mut runtime = self.runtime.lock().await;
        let handle = self.activate_locked(&mut runtime).await?;
        let endpoint = handle.endpoint_id_string();
        let address = serde_json::to_string(&handle.endpoint_addr())
            .map_err(|_| ApiError::backend_error("endpoint address unavailable"))?;
        let directory = self.mesh_dir.clone();
        tokio::task::spawn_blocking(move || {
            pharos_mesh::issue_node_invitation(&directory, &endpoint, &address, roles, lifetime_ms)
        })
        .await
        .map_err(|_| ApiError::backend_error("invitation issuer unavailable"))?
        .map_err(|_| ApiError::invalid_request("invitation refused by current node authority"))
    }
    async fn join_invitation_inner(
        &self,
        invitation: TrustInvitation,
        roles: Vec<String>,
    ) -> ApiResult<PairingChange<pharos_mesh::PairingJoinOutcome>> {
        let mut runtime = self.runtime.lock().await;
        let handle = self.prepare_change(&mut runtime).await?;
        let directory = self.mesh_dir.clone();
        let result = tokio::task::spawn_blocking(move || {
            pharos_mesh::join_invitation(&directory, &invitation, roles)
        })
        .await;
        let admission = match result {
            Ok(Ok(result)) => result,
            _ => return Err(change_error(&runtime)),
        };
        let activation_error = self
            .activate_locked(&mut runtime)
            .await
            .err()
            .map(|_| "admission persisted; route activation failed; reconcile explicitly");
        Ok(PairingChange {
            admission,
            contact: Self::contact(&handle),
            runtime: Self::status_of(&runtime),
            activation_error,
        })
    }
    async fn publish_acceptance_inner(
        &self,
        invitation: TrustInvitation,
        acceptance: TrustAcceptance,
        contact: Option<PairingContact>,
    ) -> ApiResult<PairingChange<pharos_mesh::PairingReceipt>> {
        let dial = contact
            .as_ref()
            .map(|contact| contact.dial(&acceptance.accepter_endpoint_id))
            .transpose()?;
        let mut runtime = self.runtime.lock().await;
        let handle = self.prepare_change(&mut runtime).await?;
        let directory = self.mesh_dir.clone();
        let result = tokio::task::spawn_blocking(move || {
            let receipt = pharos_mesh::publish_acceptance(&directory, &invitation, &acceptance)?;
            // Routing metadata is a separate atomic update, never a grant.
            // A crash between admission and this update leaves a receipt and
            // possibly no usable route; exact retry cannot restore revoked roles.
            let contact_ok = dial
                .map(|dial| {
                    pharos_mesh::update_peer_contact(
                        &directory,
                        &acceptance.accepter_device_id,
                        &acceptance.accepter_roles,
                        &dial,
                    )
                })
                .transpose()
                .is_ok();
            Ok::<_, pharos_mesh::MeshError>((receipt, contact_ok))
        })
        .await;
        let (admission, contact_ok) = match result {
            Ok(Ok(result)) => result,
            _ => return Err(change_error(&runtime)),
        };
        let activation_error = if !contact_ok {
            Some("admission persisted; contact publication failed; reconcile explicitly")
        } else {
            self.activate_locked(&mut runtime)
                .await
                .err()
                .map(|_| "admission persisted; route activation failed; reconcile explicitly")
        };
        Ok(PairingChange {
            admission,
            contact: Self::contact(&handle),
            runtime: Self::status_of(&runtime),
            activation_error,
        })
    }
}
fn change_error(runtime: &MeshRuntime) -> ApiError {
    ApiError::WebDetailed {
        status:axum::http::StatusCode::BAD_GATEWAY,code:"pairingOutcomeUnverified",
        message:"pairing did not return a verified result; durable admission may exist; inspect current configuration and explicitly reconcile before retrying".into(),
        details:serde_json::json!({"runtime":MachineMeshController::status_of(runtime)}),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InviteRequest {
    #[serde(default = "default_roles")]
    roles: Vec<String>,
    #[serde(default = "default_lifetime")]
    lifetime_ms: i64,
}
fn default_roles() -> Vec<String> {
    vec!["host".into(), "replica".into()]
}
fn default_lifetime() -> i64 {
    600_000
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JoinRequest {
    invitation: TrustInvitation,
    roles: Option<Vec<String>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublishRequest {
    invitation: TrustInvitation,
    acceptance: TrustAcceptance,
    contact: Option<PairingContact>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RouteRequest {
    machine_id: String,
    route: PeerRoute,
}
async fn route_get(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::extract::Path(machine): axum::extract::Path<String>,
) -> ApiResult<impl axum::response::IntoResponse> {
    Ok(private_json(
        controller(&state)?.peer_route(&machine).await?,
    ))
}
async fn route_set(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::Json(request): axum::Json<RouteRequest>,
) -> ApiResult<impl axum::response::IntoResponse> {
    Ok(private_json(
        controller(&state)?
            .set_peer_route(request.machine_id, request.route)
            .await?,
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DiscoveryRequest {
    #[serde(default = "discovery_window")]
    wait_ms: u64,
}
fn discovery_window() -> u64 {
    2000
}
async fn discover(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::Json(request): axum::Json<DiscoveryRequest>,
) -> ApiResult<impl axum::response::IntoResponse> {
    Ok(private_json(
        controller(&state)?.observe_lan(request.wait_ms).await?,
    ))
}
fn controller(state: &AppState) -> ApiResult<Arc<MachineMeshController>> {
    state
        .machine_mesh_controller()
        .ok_or_else(|| ApiError::backend_error("machine mesh controller unavailable"))
}
fn private_json<T: Serialize>(value: T) -> impl axum::response::IntoResponse {
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        axum::Json(value),
    )
}
async fn status(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> ApiResult<impl axum::response::IntoResponse> {
    Ok(private_json(controller(&state)?.status().await))
}
async fn activate(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> ApiResult<impl axum::response::IntoResponse> {
    Ok(private_json(controller(&state)?.activate().await?))
}
async fn invite(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::Json(request): axum::Json<InviteRequest>,
) -> ApiResult<impl axum::response::IntoResponse> {
    Ok(private_json(
        controller(&state)?
            .issue_invitation(request.roles, request.lifetime_ms)
            .await?,
    ))
}
async fn join(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::Json(request): axum::Json<JoinRequest>,
) -> ApiResult<impl axum::response::IntoResponse> {
    let roles = request
        .roles
        .unwrap_or_else(|| request.invitation.requested_roles.clone());
    Ok(private_json(
        controller(&state)?
            .join_invitation(request.invitation, roles)
            .await?,
    ))
}
async fn publish(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::Json(request): axum::Json<PublishRequest>,
) -> ApiResult<impl axum::response::IntoResponse> {
    Ok(private_json(
        controller(&state)?
            .publish_acceptance(request.invitation, request.acceptance, request.contact)
            .await?,
    ))
}
/// Mounted under the existing owner bearer middleware. None of these routes is
/// a scoped Chat relay/member path. Local unauthed mode retains its existing
/// loopback-only trust model; deployment must configure an owner token.
pub(crate) fn routes() -> axum::Router<AppState> {
    axum::Router::new()
        .route("/api/v1/machines/discovery", axum::routing::post(discover))
        .route("/api/v1/pairing/route", axum::routing::post(route_set))
        .route(
            "/api/v1/pairing/route/{machine}",
            axum::routing::get(route_get),
        )
        .route("/api/v1/pairing/status", axum::routing::get(status))
        .route("/api/v1/pairing/activate", axum::routing::post(activate))
        .route("/api/v1/pairing/invitations", axum::routing::post(invite))
        .route("/api/v1/pairing/join", axum::routing::post(join))
        .route("/api/v1/pairing/publish", axum::routing::post(publish))
}

#[cfg(test)]
mod route_tests {
    use super::*;
    #[test]
    fn route_selection_rejects_invalid_addresses_and_unknown_fields() {
        for value in [
            serde_json::json!({"transport":"auto"}),
            serde_json::json!({"transport":"iroh","host":"untrusted"}),
            serde_json::json!({"transport":"tcp","host":"peer.local","port":12,"roles":["controller"]}),
        ] {
            assert!(serde_json::from_value::<PeerRoute>(value).is_err());
        }
        for (host, port) in [("peer.local", 0), ("peer.local/path", 12), (" ", 12)] {
            assert!(
                PeerRoute::Tcp {
                    host: host.into(),
                    port
                }
                .address()
                .is_err()
            );
        }
        assert!((PeerRoute::Iroh {}).address().unwrap().is_none());
        assert_eq!(
            PeerRoute::Tcp {
                host: "peer.local".into(),
                port: 1234
            }
            .address()
            .unwrap()
            .unwrap()
            .port,
            1234
        );
    }
}
