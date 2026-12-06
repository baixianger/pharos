//! Owner Node directory resolution; handler and HTTP acceptance pending.
use serde_json::{Value, json};
pub(super) fn install(doc: &mut Value) {
    let s = doc["components"]["schemas"].as_object_mut().unwrap();
    s.insert("NodeDirectoryResolveRequest".into(),json!({"type":"object","additionalProperties":false,"required":["serverOrigin","tenantId","serverNodeId","sessionRef"],"properties":{"serverOrigin":{"type":"string","minLength":1},"tenantId":{"type":"string","minLength":1},"serverNodeId":{"type":"string","minLength":1},"sessionRef":{"type":"string","minLength":1}},"description":"Each field must be nonempty, at most 512 UTF-8 bytes and contain no control characters."}));
    s.insert("NodeDirectoryResolveResponse".into(),json!({"type":"object","required":["localNodeId","sessionId","revision"],"properties":{"localNodeId":{"type":"string"},"sessionId":{"type":"string"},"revision":{"type":"integer","minimum":1,"maximum":9007199254740991i64}}}));
    let mut op = json!({"operationId":"resolveNodeDirectorySession","x-pharos-role":"node","x-pharos-schema-status":"incomplete","security":[{"PharosOwnerBearer":[]}],"description":"Owner-authorized Node-local resolution of a Server-qualified published session. A definitive denial differs from temporary remote unavailability; online verification uses the bound Server origin.","requestBody":{"required":true,"content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeDirectoryResolveRequest"}}}},"responses":{"200":{"description":"Resolved local Node and Session","content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeDirectoryResolveResponse"}}}},"400":{"description":"Request rejected","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"const":"invalidRequest"}}}}}}}},"403":{"description":"Request rejected","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"const":"forbidden"}}}}}}}},"503":{"description":"Request rejected","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"const":"unavailable"}}}}}}}}}});
    op["responses"]["401"] = json!({"description":"Owner bearer authentication rejected.","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code","message"],"properties":{"code":{"const":"unauthorized"},"message":{"const":"missing or invalid bearer token"}}}}}}}});
    for response in op["responses"].as_object_mut().unwrap().values_mut() {
        response["headers"] =
            json!({"Cache-Control":{"required":true,"schema":{"const":"no-store"}}});
    }
    doc["paths"]["/api/v1/node/directory/resolve"]["post"] = op.clone();
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert("NodeDirectoryResolveNodeRequest".into(), json!({"type":"object","additionalProperties":false,"required":["serverOrigin","tenantId","serverNodeId"],"properties":{"serverOrigin":{"type":"string","minLength":1},"tenantId":{"type":"string","minLength":1},"serverNodeId":{"type":"string","minLength":1}},"description":"Nonempty UTF-8 strings of at most 512 bytes without control characters."}));
    schemas.insert("NodeDirectoryResolveNodeResponse".into(), json!({"type":"object","additionalProperties":false,"required":["localNodeId"],"properties":{"localNodeId":{"type":"string","minLength":1}}}));
    op["operationId"] = json!("resolveNodeDirectoryNode");
    op["description"] = json!("Node-local owner mapping: owner bearer required and online enrollment verified on each request. Without a configured browser bridge, native clients omit Origin and browser origins are rejected. With a configured bridge, exactly one matching Origin is required.");
    op["parameters"] = json!([{"name":"Origin","in":"header","required":false,"description":"Omit for native owner calls when no browser bridge is configured. A configured browser bridge requires exactly one matching Origin; other or duplicate origins are rejected.","schema":{"type":"string","minLength":1}}]);
    op["requestBody"]["content"]["application/json"]["schema"]["$ref"] = json!("#/components/schemas/NodeDirectoryResolveNodeRequest");
    op["responses"]["200"]["description"] = json!("Resolved local Node identity");
    op["responses"]["200"]["content"]["application/json"]["schema"]["$ref"] = json!("#/components/schemas/NodeDirectoryResolveNodeResponse");
    doc["paths"]["/api/v1/node/directory/resolve-node"]["post"] = op;
}
