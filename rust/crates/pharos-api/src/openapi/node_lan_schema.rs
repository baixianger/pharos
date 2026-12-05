//! Owner-only facade for the dedicated same-account Node read transport.
use serde_json::{Value, json};

pub(super) fn install(doc: &mut Value) {
    let node_id = json!({"type":"string","pattern":"^ed25519:[0-9a-f]{64}$"});
    let text = json!({"type":"string","minLength":1});
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert("NodeLanPeer".into(), json!({"type":"object","required":["nodeId","localNodeId"],"properties":{"nodeId":node_id,"localNodeId":text}}));
    schemas.insert("NodeLanPeers".into(), json!({"type":"object","required":["source","peers"],"properties":{"source":{"const":"lan","type":"string"},"peers":{"type":"array","maxItems":256,"items":{"$ref":"#/components/schemas/NodeLanPeer"}}},"description":"Currently authorized same-account bindings. A listed peer is not proof of LAN reachability. Discovery observations, if supplied, are address hints only."}));
    schemas.insert("NodeLanDiscoveryRequest".into(), json!({"type":"object","additionalProperties":false,"required":["waitMs"],"properties":{"waitMs":{"type":"integer","minimum":250,"maximum":10000}}}));
    schemas.insert("NodeLanDiscoveryResponse".into(), json!({"type":"object","required":["source"],"properties":{"source":{"type":"string","const":"lan"}},"description":"Completed bounded address observation. This operation updates hints, not grants; read /peers separately for currently authorized bindings."}));
    schemas.insert("NodeLanRouteRequest".into(), json!({"type":"object","additionalProperties":false,"required":["host","port"],"properties":{"host":{"type":"string","minLength":1,"maxLength":253,"description":"Literal private LAN IP; loopback is supported for local transport validation. Not an authorization claim."},"port":{"type":"integer","minimum":1,"maximum":65535}}}));
    schemas.insert("NodeLanRoute".into(), json!({"type":"object","required":["source","nodeId","localNodeId","host","port"],"properties":{"source":{"const":"lan","type":"string"},"nodeId":node_id,"localNodeId":text,"host":{"type":"string"},"port":{"type":"integer","minimum":1,"maximum":65535}}}));
    schemas.insert("NodeLanSession".into(), json!({"type":"object","required":["sessionId","machineId","agentType","workspacePath","title","status","updatedAt","avatarSeed"],"properties":{"sessionId":text,"machineId":text,"agentType":text,"workspacePath":{"type":"string"},"title":{"type":"string"},"status":{"type":"string"},"updatedAt":{"type":"string"},"avatarSeed":{"type":"string"},"archived":{"type":"boolean"},"inventoryStale":{"type":"boolean"},"provenance":{"type":"string"},"nativeId":{"type":"string"},"latestMessagePreview":{"type":"string"}}}));
    schemas.insert("NodeLanSessions".into(), json!({"type":"object","required":["source","serverNodeId","machineId","sessions","inventoryStale","sourceComplete"],"properties":{"source":{"const":"lan","type":"string"},"serverNodeId":node_id,"machineId":text,"sessions":{"type":"array","items":{"$ref":"#/components/schemas/NodeLanSession"}},"inventoryStale":{"type":"boolean"},"sourceComplete":{"type":"boolean"},"nextCursor":{"type":["string","null"]},"transportStale":{"type":"boolean"},"staleProviders":{"type":"array","items":{"type":"string"}},"observation":{"type":"object"}},"description":"Actual owner inventory and observations. Staleness and completeness are independent of authenticated transport; a source failure is not a fresh empty list."}));
    schemas.insert("NodeLanUsage".into(), json!({"type":"object","required":["source","serverNodeId","machineId","displayName","reachable","updatedAt","providers"],"properties":{"source":{"const":"lan","type":"string"},"serverNodeId":node_id,"machineId":text,"displayName":{"type":"string"},"reachable":{"type":"boolean"},"updatedAt":{"type":"string"},"providers":{"type":"array","items":{"type":"object"}},"systemMetrics":{"type":"object"},"observation":{"type":"object"}},"description":"Actual cached owner hardware/quota observations, with their original timestamps. Reading does not force provider refresh."}));
    schemas.insert("NodeLanTurn".into(), json!({"type":"object","required":["turnId","sessionId","turnNumber","status","createdAt"],"properties":{"turnId":text,"sessionId":text,"turnNumber":{"type":"integer","minimum":0},"status":{"type":"string"},"createdAt":{"type":"string"},"completedAt":{"type":"string"},"assistantText":{"type":"array","items":{"type":"string"}},"parts":{"type":"array","items":{"type":"object","required":["type"],"properties":{"type":{"type":"string","enum":["userText","text","reasoning","toolCall","usage","error","step"]},"text":{"type":"string"},"name":{"type":"string"},"message":{"type":"string"}}}}}}));
    schemas.insert("NodeLanHistory".into(), json!({"type":"array","items":{"$ref":"#/components/schemas/NodeLanTurn"},"description":"Canonical history from the selected owner. Unsupported or failed history is an error, never an empty substitute."}));
    schemas.insert("NodeLanError".into(), json!({"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"type":"string"},"message":{"type":"string"}}}}}));

    for (suffix, method, operation, response, request) in [
        ("/peers", "get", "listNodeLanPeers", "NodeLanPeers", None),
        (
            "/discovery",
            "post",
            "discoverNodeLanPeers",
            "NodeLanDiscoveryResponse",
            Some("NodeLanDiscoveryRequest"),
        ),
        (
            "/peers/{nodeId}/route",
            "put",
            "setNodeLanPeerRoute",
            "NodeLanRoute",
            Some("NodeLanRouteRequest"),
        ),
        (
            "/peers/{nodeId}/sessions",
            "get",
            "listNodeLanSessions",
            "NodeLanSessions",
            None,
        ),
        (
            "/peers/{nodeId}/usage",
            "get",
            "getNodeLanUsage",
            "NodeLanUsage",
            None,
        ),
        (
            "/peers/{nodeId}/sessions/{sessionId}/history",
            "get",
            "getNodeLanHistory",
            "NodeLanHistory",
            None,
        ),
    ] {
        let mut op = json!({"operationId":operation,"x-pharos-role":"node","x-pharos-schema-status":"complete","security":[{"PharosOwnerBearer":[]}],"description":"Owner-only local facade. Remote reads require dedicated mutually authenticated Node TLS plus fresh same-origin, same-tenant, same-principal enrollment and membership verification on both Nodes. No actions, general proxy, offline grants or cross-route fallback.","responses":{"200":{"description":"Success","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{response}")}}}}}});
        let mut params = Vec::new();
        if suffix.contains("{nodeId}") {
            params.push(json!({"name":"nodeId","in":"path","required":true,"schema":node_id}));
        }
        if suffix.contains("{sessionId}") {
            params.push(json!({"name":"sessionId","in":"path","required":true,"schema":text}));
        }
        if !params.is_empty() {
            op["parameters"] = json!(params);
        }
        if let Some(schema) = request {
            op["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{schema}")}}}});
        }
        for (status, description) in [
            ("400", "Invalid request"),
            ("401", "Local owner bearer rejected"),
            (
                "503",
                "LAN route, source or authorization unavailable; no fallback",
            ),
        ] {
            op["responses"][status] = json!({"description":description,"content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeLanError"}}}});
        }
        // Framework body/path rejections may be plain text; no-store applies
        // outside owner authentication, including its rejected responses.
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        for value in op["responses"].as_object_mut().unwrap().values_mut() {
            value["headers"] = json!({"Cache-Control":{"required":true,"schema":{"type":"string","const":"no-store"}}});
        }
        doc["paths"][format!("/api/v1/node/lan{suffix}")][method] = op;
    }
}
