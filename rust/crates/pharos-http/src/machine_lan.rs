//! Owner-only bounded LAN observations. Pairing labels come from the existing
//! directory at response time; neither a beacon nor a label grants authority.
use super::*;
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineLanCandidate {
    #[serde(flatten)]
    pub observation: pharos_mesh::LanCandidate,
    pub pairing_match: &'static str,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineLanObservation {
    pub source: &'static str,
    pub sampled_at: String,
    pub window_ms: u64,
    pub window_complete: bool,
    pub candidates: Vec<MachineLanCandidate>,
    pub local_discovery: pharos_mesh::LanDiscoveryStatus,
}
fn discovery_error(error: pharos_mesh::LanDiscoveryError) -> ApiError {
    let status = match error {
        pharos_mesh::LanDiscoveryError::Invalid => axum::http::StatusCode::BAD_REQUEST,
        pharos_mesh::LanDiscoveryError::Busy => axum::http::StatusCode::CONFLICT,
        _ => axum::http::StatusCode::SERVICE_UNAVAILABLE,
    };
    ApiError::Web {
        status,
        code: "discoveryUnavailable",
        message: error.to_string(),
        field: None,
    }
}
impl MachineMeshController {
    pub(super) fn ensure_lan_locked(
        &self,
        runtime: &mut MeshRuntime,
    ) -> ApiResult<Arc<pharos_mesh::LanDiscovery>> {
        if runtime.closed {
            return Err(ApiError::backend_error("machine mesh controller is closed"));
        }
        if runtime.lan.is_none() {
            match pharos_mesh::LanDiscovery::new() {
                Ok(lan) => {
                    runtime.lan = Some(Arc::new(lan));
                    runtime.lan_error = None;
                }
                Err(error) => {
                    runtime.lan_error = Some("bonjourSetupUnavailable");
                    return Err(discovery_error(error));
                }
            }
        }
        let lan = runtime.lan.as_ref().unwrap().clone();
        if runtime.active
            && let Some(handle) = &runtime.handle
            && let Some(address) = handle.transport_status().tcp_local_address
        {
            let owner = self.owner_state.hosts.get_host(LOCAL_HOST_ID)?.host_id;
            if let Err(error) = lan.advertise(&owner, &handle.endpoint_id_string(), address) {
                runtime.lan_error = Some("bonjourAdvertisementUnavailable");
                return Err(discovery_error(error));
            }
        }
        Ok(lan)
    }
    pub async fn observe_lan(self: &Arc<Self>, window_ms: u64) -> ApiResult<MachineLanObservation> {
        if !(250..=10_000).contains(&window_ms) {
            return Err(ApiError::invalid_request(
                "waitMs must be between250 and10000",
            ));
        }
        let lan = {
            let mut runtime = self.runtime.lock().await;
            self.ensure_lan_locked(&mut runtime)?
        };
        let observed = lan.observe(window_ms).await.map_err(discovery_error)?;
        // Re-read after the scan so revocation during the observation window
        // cannot be presented as a current pairing match.
        let runtime = self.runtime.lock().await;
        if runtime.closed {
            return Err(ApiError::backend_error("machine mesh controller is closed"));
        }
        let identity = pharos_mesh::load_identity(&self.mesh_dir)
            .map_err(|_| ApiError::backend_error("machine identity unavailable"))?;
        let peers = pharos_mesh::load_peers(&self.mesh_dir)
            .map_err(|_| ApiError::backend_error("paired directory unavailable"))?;
        peer_dials(&identity, &peers)?;
        let candidates = observed
            .candidates
            .into_iter()
            .map(|observation| {
                let pairing_match = if observation.machine_id == identity.device_id {
                    "localIdentityClaim"
                } else {
                    match peers.iter().find(|p| p.device_id == observation.machine_id) {
                        None => "unpaired",
                        Some(peer) if peer.endpoint_id == observation.endpoint_id => {
                            "matchesPairedRecord"
                        }
                        Some(_) => "endpointMismatch",
                    }
                };
                MachineLanCandidate {
                    observation,
                    pairing_match,
                }
            })
            .collect();
        Ok(MachineLanObservation {
            source: observed.source,
            sampled_at: observed.sampled_at,
            window_ms: observed.window_ms,
            window_complete: observed.window_complete,
            candidates,
            local_discovery: lan.status(),
        })
    }
}
