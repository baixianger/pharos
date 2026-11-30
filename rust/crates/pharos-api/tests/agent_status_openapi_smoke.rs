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
