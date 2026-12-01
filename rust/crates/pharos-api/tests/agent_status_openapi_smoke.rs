#[test]
fn agent_status_openapi_paths_present() {
    let node = pharos_api::openapi_json();
    assert_eq!(
        node["paths"]["/api/v1/sessions/status"]["post"]["operationId"],
        "reportAgentStatus"
    );
    assert_eq!(
        node["paths"]["/api/v1/sessions/status/outbound"]["get"]["operationId"],
        "listOutboundAgentStatus"
    );
    assert_eq!(
        node["paths"]["/api/v1/sessions/status/outbound"]["post"]["operationId"],
        "acknowledgeOutboundAgentStatus"
    );
    assert_eq!(
        node["paths"]["/api/v1/sessions/status/outbound/replay"]["post"]["operationId"],
        "replayOutboundAgentStatus"
    );
    let server = pharos_api::server_openapi_json();
    assert_eq!(
        server["paths"]["/api/v1/tenants/{tenant}/nodes/{nodeId}/sessions/{sessionId}/status"]["get"]
            ["operationId"],
        "getHostedAgentStatus"
    );
    assert_eq!(
        server["components"]["schemas"]["NodeStreamAgentStatusFrame"]["properties"]["type"]["const"],
        "agentStatus"
    );
}

#[test]
fn desktop_control_node_stream_schema_is_typed() {
    let server = pharos_api::server_openapi_json();
    let schemas = &server["components"]["schemas"];
    assert!(
        schemas["NodeCapability"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "desktop.control")
    );
    let request = &schemas["NodeDesktopControlRequest"];
    assert_eq!(request["required"], serde_json::json!(["command"]));
    assert_eq!(request["properties"]["timeoutMs"]["maximum"], 120000);
    let result = &schemas["NodeDesktopControlResult"];
    assert_eq!(
        result["properties"]["artifact"]["$ref"],
        "#/components/schemas/NodeDesktopControlArtifact"
    );
    assert_eq!(result["properties"]["timedOut"]["type"], "boolean");
}
