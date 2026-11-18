use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use pharos_protocol::{
    ReplicaRpcOperation,
    host_machine::{
        HostMachineQuery, HostMachineQueryData, HostMachineQueryRequest, HostMachineQueryResponse,
    },
};
use pharos_replica::{
    HostMachineFuture, HostMachineHandler, HostMachineService, HostSessionFault, ReplicaRpcHeader,
};

struct Reader {
    calls: Arc<AtomicUsize>,
    foreign: bool,
}

impl HostMachineHandler for Reader {
    fn query(&self, request: HostMachineQueryRequest) -> HostMachineFuture<'_> {
        Box::pin(async move {
            tokio::task::yield_now().await;
            self.calls.fetch_add(1, Ordering::SeqCst);
            let owner = if self.foreign {
                "other"
            } else {
                &request.host_device_id
            };
            Ok(HostMachineQueryResponse::new(
                owner,
                HostMachineQueryData::Sessions {
                    machine_id: owner.into(),
                    observation: None,
                    inventory_stale: false,
                    stale_providers: vec![],
                    sessions: vec![],
                },
            ))
        })
    }
}

fn header() -> ReplicaRpcHeader {
    ReplicaRpcHeader::request(ReplicaRpcOperation::HostMachineQuery, "group", 3)
}
fn request() -> HostMachineQueryRequest {
    HostMachineQueryRequest::new("owner", HostMachineQuery::Sessions {})
}
fn service(peers: Vec<String>, foreign: bool) -> (HostMachineService, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    (
        HostMachineService::new(
            "owner".into(),
            "group".into(),
            3,
            peers,
            Some(Arc::new(Reader {
                calls: calls.clone(),
                foreign,
            })),
        ),
        calls,
    )
}

#[tokio::test]
async fn a_paired_peer_reads_only_the_selected_owner() {
    let (service, calls) = service(vec!["paired".into()], false);
    let response = service.query("paired", &header(), request()).await.unwrap();
    assert_eq!(response.host_device_id, "owner");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn missing_pair_wrong_group_epoch_and_forged_envelopes_never_read_local_data() {
    let (service, calls) = service(vec!["paired".into()], false);
    let mut bad = vec![header(); 6];
    bad[0].trust_group_id = "foreign".into();
    bad[1].membership_epoch = 2;
    bad[2].version = 2;
    bad[3].operation = ReplicaRpcOperation::HostSessionAction;
    bad[4] = header().response_for();
    bad[5].error_code = Some("invented".into());
    for h in bad {
        assert!(service.query("paired", &h, request()).await.is_err());
    }
    assert!(matches!(
        service.query("unpaired", &header(), request()).await,
        Err(HostSessionFault::Unauthorized(_))
    ));
    let mut foreign = request();
    foreign.host_device_id = "other".into();
    assert!(service.query("paired", &header(), foreign).await.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let (empty, calls) = self::service(vec![], false);
    assert!(matches!(
        empty.query("paired", &header(), request()).await,
        Err(HostSessionFault::Unauthorized(_))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_handler_cannot_return_another_owners_observations() {
    let (service, calls) = service(vec!["paired".into()], true);
    assert!(matches!(
        service.query("paired", &header(), request()).await,
        Err(HostSessionFault::Internal(_))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn every_response_must_correlate_before_success_or_error_is_consumed() {
    let request = header();
    assert!(
        request
            .response_for()
            .validate_response_for(&request)
            .is_ok()
    );
    assert!(
        request
            .error_for("unavailable")
            .validate_response_for(&request)
            .is_ok()
    );
    let mut bad = vec![request.response_for(); 8];
    bad[0].request_id = uuid::Uuid::new_v4();
    bad[1].operation = ReplicaRpcOperation::HostSessionQuery;
    bad[2].membership_epoch += 1;
    bad[3].trust_group_id = "foreign".into();
    bad[4].version += 1;
    bad[5] = request.clone();
    bad[6].error_code = Some("not-an-error".into());
    bad[7] = request.error_for("");
    for reply in bad {
        assert!(reply.validate_response_for(&request).is_err());
    }
}
