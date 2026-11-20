//! Real owning-host services/discovery + paired authorization + caller router
//! and SQLite, with a controlled in-process transport (not a socket/host proof).
use async_trait::async_trait;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use pharos_http::{
    AppState, RealOptions, api_router, build_real_app_state,
    machine_mesh::{MachineOwnerHandler, start_machine_mesh},
    machine_remote::{
        MachineObservationHub, MachinePeerBinding, RemoteMachineFault, RemoteMachineSource,
    },
};
use pharos_mesh::{HostMachineHandler, HostMachineService, HostSessionFault, MeshPeerRecord};
use pharos_protocol::host_machine::{
    HostMachineQuery, HostMachineQueryData, HostMachineQueryRequest, HostMachineQueryResponse,
};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use tower::ServiceExt;

struct AuthorizedSource {
    binding: MachinePeerBinding,
    service: Arc<HostMachineService>,
}
#[async_trait]
impl RemoteMachineSource for AuthorizedSource {
    fn binding(&self) -> &MachinePeerBinding {
        &self.binding
    }
    async fn query(
        &self,
        request: HostMachineQueryRequest,
    ) -> Result<HostMachineQueryResponse, RemoteMachineFault> {
        let header = serde_json::from_value(json!({"version":1,"requestId":"00000000-0000-0000-0000-000000000001",
            "operation":"host.machine.query.v1","trustGroupId":self.binding.trust_group,"membershipEpoch":self.binding.epoch,"disposition":"request"})).unwrap();
        self.service
            .query("controlled-caller", &header, request)
            .await
            .map_err(|_| RemoteMachineFault::Invalid)
    }
}
fn owner(root: &Path) -> AppState {
    let state = build_real_app_state(RealOptions::new(root)).unwrap();
    state.hosts.set_discovery_root(root);
    state.hosts.set_agent_override("local", vec![]);
    std::fs::create_dir_all(root.join(".codex/sessions")).unwrap();
    std::fs::write(
        root.join(".codex/sessions/native.jsonl"),
        r#"{"session_id":"owned-native-id","cwd":"/owned/project","title":"Owned session"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join(".pharos")).unwrap();
    std::fs::write(root.join(".pharos/usage.json"), json!({"sampledAt":"2000-01-01T00:00:00Z","systemMetrics":{"cpuPercent":23.0,"sampledAt":"2000-01-01T00:00:00Z"}}).to_string()).unwrap();
    state
}

#[tokio::test]
async fn owner_services_cross_the_paired_read_boundary_and_caller_http_mapping() {
    let dir = tempfile::tempdir().unwrap();
    let owning = owner(&dir.path().join("owner"));
    let identity = pharos_mesh::load_identity(&dir.path().join("owner/mesh")).unwrap();
    let handler = Arc::new(MachineOwnerHandler::new(
        &owning.hosts,
        owning.sessions.clone(),
    ));
    let service = Arc::new(HostMachineService::new(
        identity.device_id.clone(),
        identity.trust_group_id.clone(),
        identity.membership_epoch,
        vec!["controlled-caller".into()],
        Some(handler),
    ));
    let source = Arc::new(AuthorizedSource {
        binding: MachinePeerBinding {
            owner: identity.device_id.clone(),
            endpoint: "controlled-owner-endpoint".into(),
            trust_group: identity.trust_group_id,
            epoch: identity.membership_epoch,
        },
        service,
    });
    let caller = build_real_app_state(RealOptions::new(dir.path().join("caller"))).unwrap();
    let mut descriptor = owning.hosts.get_host("local").unwrap();
    descriptor.is_this_host = false;
    descriptor.reachable = false;
    caller.hosts.upsert_host(descriptor);
    caller
        .hosts
        .set_remote_observations(Arc::new(
            MachineObservationHub::open(&dir.path().join("caller/cache.sqlite3"), vec![source])
                .unwrap(),
        ))
        .unwrap();
    let app = api_router(caller);
    for resource in ["sessions", "usage"] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/machines/{}/{resource}",
                        identity.device_id
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let body: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["machineId"], identity.device_id);
        if resource == "sessions" {
            let session = body["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["nativeId"] == "owned-native-id")
                .unwrap();
            assert_eq!(session["provenance"], "discovered");
            assert!(
                session["resumeCommand"]
                    .as_str()
                    .unwrap()
                    .contains("owned-native-id")
            );
            assert!(
                session["sessionId"]
                    .as_str()
                    .unwrap()
                    .starts_with(&format!("peer:{}:", identity.device_id))
            );
        } else {
            assert_eq!(body["systemMetrics"]["cpuPercent"], 23.0);
            assert_eq!(body["systemMetrics"]["sampledAt"], "2000-01-01T00:00:00Z");
        }
    }
}

#[tokio::test]
async fn owner_hook_rejects_foreign_targets_and_does_not_keep_registry_alive() {
    let dir = tempfile::tempdir().unwrap();
    let owning = owner(dir.path());
    let id = owning.hosts.get_host("local").unwrap().host_id;
    let handler = MachineOwnerHandler::new(&owning.hosts, owning.sessions.clone());
    assert!(matches!(
        handler
            .query(HostMachineQueryRequest::new(
                "foreign",
                HostMachineQuery::Sessions {}
            ))
            .await,
        Err(HostSessionFault::InvalidRequest(_))
    ));
    let response = handler
        .query(HostMachineQueryRequest::new(
            &id,
            HostMachineQuery::Sessions {},
        ))
        .await
        .unwrap();
    assert!(matches!(
        response.data,
        HostMachineQueryData::Sessions { .. }
    ));
    let weak = Arc::downgrade(&owning.hosts);
    drop(owning);
    assert!(weak.upgrade().is_none());
    assert!(matches!(
        handler
            .query(HostMachineQueryRequest::new(
                &id,
                HostMachineQuery::Sessions {}
            ))
            .await,
        Err(HostSessionFault::AdapterUnavailable(_))
    ));
}

#[tokio::test]
async fn an_unpaired_backend_starts_without_a_mesh_bind_or_remote_cache() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    assert!(
        start_machine_mesh(&mut state, &dir.path().join("mesh"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(!dir.path().join("mesh/iroh-endpoint.lock").exists());
    assert!(
        !dir.path()
            .join("mesh/machine-observations.sqlite3")
            .exists()
    );
}

#[tokio::test]
async fn an_invalid_registered_endpoint_fails_before_trying_to_bind() {
    let dir = tempfile::tempdir().unwrap();
    let mesh = dir.path().join("mesh");
    let mut state = build_real_app_state(RealOptions::new(dir.path())).unwrap();
    // Simulate corrupted/legacy on-disk input; the public writer rejects it.
    std::fs::write(
        mesh.join("peers.json"),
        serde_json::to_vec(&vec![MeshPeerRecord {
            device_id: "peer".into(),
            endpoint_id: "invalid".into(),
            display_name: "Peer".into(),
            roles: vec![],
            endpoint_addr_json: None,
            tcp_address: None,
        }])
        .unwrap(),
    )
    .unwrap();
    state.hosts.upsert_host(pharos_api::HostDescriptor {
        host_id: "peer".into(),
        display_name: "Peer".into(),
        hostname: None,
        platform: None,
        arch: None,
        roles: vec![],
        reachable: false,
        last_seen_at: None,
        is_this_host: false,
        agents: vec![],
    });
    assert!(start_machine_mesh(&mut state, &mesh).await.is_err());
    assert!(!mesh.join("iroh-endpoint.lock").exists());
}
