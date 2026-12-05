//! Server Node enrollment contracts; incomplete pending real HTTP acceptance.
use serde_json::{Value, json};
pub(super) fn install(doc: &mut Value) {
    doc["components"]["securitySchemes"]["NodeCredential"] = json!({"type":"http","scheme":"bearer","description":"One-time-issued phn1_ machine credential; Grants the caller's bound Node status and same-account peer verification, not execution or human-session authority."});
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert("NodeChallenge".into(),json!({"type":"object","required":["challengeId","nonce","expiresAt"],"properties":{"challengeId":{"type":"string"},"nonce":{"type":"string"},"expiresAt":{"type":"integer","format":"int64","description":"Unix seconds"}}}));
    schemas.insert("NodeEnrollmentProof".into(),json!({"type":"object","required":["version","serverOrigin","tenant","principal","challengeId","nonce","expiresAt","localNodeId","publicKey"],"properties":{"version":{"const":1},"serverOrigin":{"type":"string"},"tenant":{"type":"string"},"principal":{"type":"string"},"challengeId":{"type":"string"},"nonce":{"type":"string"},"expiresAt":{"type":"integer","format":"int64"},"localNodeId":{"type":"string"},"publicKey":{"type":"string"}},"description":"Signed pharos-protocol node_enrollment canonical bytes. The server verifies all identity/scope fields against its trusted context."}));
    schemas.insert("NodeEnrollRequest".into(),json!({"type":"object","additionalProperties":false,"required":["proof","signature"],"properties":{"proof":{"$ref":"#/components/schemas/NodeEnrollmentProof"},"signature":{"type":"string"}}}));
    schemas.insert("NodeEnrollResponse".into(),json!({"type":"object","required":["nodeId","credential"],"properties":{"nodeId":{"type":"string"},"credential":{"type":"string","writeOnly":false,"description":"Secret returned once. Never log or put into URLs; loss requires explicit recovery."}}}));
    schemas.insert("NodePeerList".into(),json!({"type":"object","additionalProperties":false,"required":["nodeId","localNodeId","ownerPrincipalId","serverOrigin","peers"],"properties":{"nodeId":{"type":"string","pattern":"^ed25519:[0-9a-f]{64}$"},"localNodeId":{"type":"string"},"ownerPrincipalId":{"type":"string"},"serverOrigin":{"type":"string"},"peers":{"type":"array","maxItems":256,"items":{"type":"object","additionalProperties":false,"required":["peerNodeId","peerLocalNodeId"],"properties":{"peerNodeId":{"type":"string","pattern":"^ed25519:[0-9a-f]{64}$"},"peerLocalNodeId":{"type":"string"}}}}}}));
    schemas.insert("NodePeerBinding".into(),json!({"type":"object","additionalProperties":false,"required":["nodeId","localNodeId","ownerPrincipalId","serverOrigin","peerNodeId","peerLocalNodeId"],"properties":{"serverOrigin":{"type":"string"},"nodeId":{"type":"string","pattern":"^ed25519:[0-9a-f]{64}$"},"localNodeId":{"type":"string"},"ownerPrincipalId":{"type":"string"},"peerNodeId":{"type":"string","pattern":"^ed25519:[0-9a-f]{64}$"},"peerLocalNodeId":{"type":"string"}}}));
    schemas.insert("NodeStatus".into(),json!({"type":"object","required":["nodeId","localNodeId","status"],"properties":{"nodeId":{"type":"string"},"localNodeId":{"type":"string"},"status":{"const":"active","description":"Credential and current membership valid; does not mean online or executable."}}}));
    schemas.insert(
        "NodeRevokeResponse".into(),
        json!({"type":"object","required":["revoked"],"properties":{"revoked":{"const":true}}}),
    );
    schemas.insert("NodeError".into(),json!({"type":"object","required":["error","contractsVersion"],"properties":{"contractsVersion":{"type":"string"},"error":{"type":"object","required":["code","message"],"properties":{"code":{"enum":["unauthorized","invalidRequest","forbidden","conflict","unavailable"]},"message":{"type":"string"}}}}}));
    let base = "/api/v1/tenants/{tenantId}/nodes";
    for (suffix, method, id, response, request, device) in [
        (
            "/challenges",
            "post",
            "createNodeChallenge",
            "NodeChallenge",
            Some("empty"),
            false,
        ),
        (
            "/enrollments",
            "post",
            "enrollNode",
            "NodeEnrollResponse",
            Some("NodeEnrollRequest"),
            false,
        ),
        ("/me", "get", "getNodeBinding", "NodeStatus", None, true),
        ("/me/peers", "get", "listSameOwnerNodePeers", "NodePeerList", None, true),
        ("/me/peers/{peerNodeId}", "get", "getSameOwnerNodePeer", "NodePeerBinding", None, true),
        (
            "/{nodeId}",
            "delete",
            "revokeNodeBinding",
            "NodeRevokeResponse",
            None,
            false,
        ),
    ] {
        let path = format!("{base}{suffix}");
        let security = if device {
            json!([{"NodeCredential":[]}])
        } else {
            json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]},{"ServerUserBearer":[]}])
        };
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":security,"description":if device {"Requires only a Node credential and current membership of its bound principal; a Cookie header is forbidden."}else{"Requires a user session, current tenant membership, and exactly one trusted Origin. Enrollment proof is bound to the authenticated principal, tenant, and public Server origin."},"responses":{"200":{"description":"Success","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{response}")}}}}}});
        for status in ["400", "401", "403", "409", "503"] {
            op["responses"][status] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeError"}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        for (status, response) in op["responses"].as_object_mut().unwrap() {
            response["headers"] = json!({"Cache-Control":{"required":status != "400","description":"JSON handler responses use no-store; Axum path rejection may omit it.","schema":{"type":"string","const":"no-store"}}});
        }
        for (status, code) in [
            ("400", "invalidRequest"),
            ("401", "unauthorized"),
            ("403", "forbidden"),
            ("409", "conflict"),
            ("503", "unavailable"),
        ] {
            op["responses"][status]["content"]["application/json"]["schema"] = json!({"allOf":[{"$ref":"#/components/schemas/NodeError"},{"type":"object","properties":{"error":{"type":"object","properties":{"code":{"const":code}}}}}]});
        }
        if suffix == "/me/peers" || suffix == "/me/peers/{peerNodeId}" {
            op["x-pharos-schema-status"] = json!("complete");
        }
        if suffix == "/me/peers/{peerNodeId}" {
            op["parameters"] = json!([{"name":"peerNodeId","in":"path","required":true,"schema":{"type":"string","pattern":"^ed25519:[0-9a-f]{64}$"}}]);
        }
        if let Some(r) = request {
            let schema = if r == "empty" {
                json!({"type":"object","maxProperties":0})
            } else {
                json!({"$ref":format!("#/components/schemas/{r}")})
            };
            op["requestBody"] =
                json!({"required":true,"content":{"application/json":{"schema":schema}}});
        }
        doc["paths"][&path][method] = op;
    }
}
