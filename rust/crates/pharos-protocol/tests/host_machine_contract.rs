use pharos_protocol::ReplicaRpcOperation;
use pharos_protocol::host_machine::{
    HostMachineQuery, HostMachineQueryRequest, HostMachineQueryResponse,
};
use serde_json::json;

fn inventory(owner: &str) -> serde_json::Value {
    json!({"payloadVersion":1,"hostDeviceId":owner,"data":{
        "type":"sessions","machineId":owner,"inventoryStale":false,
        "staleProviders":[],"sessions":[],"observation":{
            "status":"available","source":"owner_inventory",
            "sampledAt":"2026-11-18T08:00:00Z"
        }
    }})
}

#[test]
fn read_only_queries_roundtrip_and_keep_original_sample_time() {
    let request = HostMachineQueryRequest::new("host-b", HostMachineQuery::Sessions {});
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(
        value,
        json!({"payloadVersion":1,"hostDeviceId":"host-b","query":{"type":"sessions"}})
    );
    assert!(request.validate().is_ok());
    let response: HostMachineQueryResponse = serde_json::from_value(inventory("host-b")).unwrap();
    response.validate_for(&request).unwrap();
    assert_eq!(serde_json::to_value(response).unwrap(), inventory("host-b"));
    assert_eq!(
        ReplicaRpcOperation::HostMachineQuery.as_str(),
        "host.machine.query.v1"
    );
}

#[test]
fn response_cannot_change_owner_kind_or_nest_a_foreign_session() {
    let request = HostMachineQueryRequest::new("host-b", HostMachineQuery::Sessions {});
    let mut value = inventory("host-c");
    let response: HostMachineQueryResponse = serde_json::from_value(value.clone()).unwrap();
    assert!(response.validate_for(&request).is_err());
    value["hostDeviceId"] = json!("host-b");
    let response: HostMachineQueryResponse = serde_json::from_value(value).unwrap();
    assert!(response.validate_for(&request).is_err());
    let mut value = inventory("host-b");
    value["data"]["sessions"] = json!([{
        "sessionId":"s1","machineId":"host-c","agentType":"codex",
        "workspacePath":"/repo","title":"test","status":"idle",
        "updatedAt":"2026-11-18T08:00:00Z","avatarSeed":"s1"
    }]);
    let response: HostMachineQueryResponse = serde_json::from_value(value).unwrap();
    assert!(response.validate_for(&request).is_err());
    let request =
        HostMachineQueryRequest::new("host-b", HostMachineQuery::Usage { refresh: false });
    let response: HostMachineQueryResponse = serde_json::from_value(inventory("host-b")).unwrap();
    assert!(response.validate_for(&request).is_err());
}

#[test]
fn unknown_versions_and_action_payloads_are_rejected() {
    let mut request = HostMachineQueryRequest::new("host-b", HostMachineQuery::Sessions {});
    request.payload_version = 2;
    assert!(request.validate().is_err());
    assert!(
        serde_json::from_value::<HostMachineQueryRequest>(json!({
            "payloadVersion":1,"hostDeviceId":"host-b","query":{"type":"sendMessage","text":"go"}
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<HostMachineQueryRequest>(json!({
            "payloadVersion":1,"hostDeviceId":"host-b","query":{"type":"sessions","command":"go"}
        }))
        .is_err()
    );
}

#[test]
fn usage_requires_its_owner_and_keeps_typed_unknowns_and_source_time() {
    let request =
        HostMachineQueryRequest::new("host-b", HostMachineQuery::Usage { refresh: false });
    let mut value = json!({"payloadVersion":1,"hostDeviceId":"host-b","data":{
        "type":"usage","snapshot":{
            "machineId":"host-b","displayName":"B","reachable":true,
            "updatedAt":"2026-11-18T09:00:00Z",
            "providers":[{"id":"account","name":"Account","installed":true,
                "status":"stale","windows":[{"label":"Requests",
                    "usedAmount":3.0,"limitAmount":10.0,"unit":"requests"}],
                "observation":{"status":"stale","source":"magpie",
                    "sampledAt":"2026-11-17T08:00:00Z"}}],
            "systemMetrics":{"cpuPercent":12.0,"sampledAt":"2026-11-18T08:00:00Z"}
        }
    }});
    let response: HostMachineQueryResponse = serde_json::from_value(value.clone()).unwrap();
    response.validate_for(&request).unwrap();
    let back = serde_json::to_value(response).unwrap();
    let snapshot = &back["data"]["snapshot"];
    assert_eq!(
        snapshot["systemMetrics"]["sampledAt"],
        "2026-11-18T08:00:00Z"
    );
    assert_eq!(
        snapshot["providers"][0]["observation"]["sampledAt"],
        "2026-11-17T08:00:00Z"
    );
    assert_eq!(snapshot["providers"][0]["windows"][0]["unit"], "requests");
    for field in ["sessionCount", "tokensUsed", "loggedIn"] {
        assert!(snapshot["providers"][0].get(field).is_none());
    }
    assert!(
        snapshot["providers"][0]["windows"][0]
            .get("usedPercent")
            .is_none()
    );
    value["data"]["snapshot"]["machineId"] = json!("other");
    let response: HostMachineQueryResponse = serde_json::from_value(value).unwrap();
    assert!(response.validate_for(&request).is_err());
}
