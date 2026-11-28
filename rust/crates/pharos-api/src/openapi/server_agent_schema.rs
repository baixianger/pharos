//! Server Agent registry contract; hosted deployment coverage remains partial.
use serde_json::{json, Value};
pub(super) fn install(doc: &mut Value) {
    let capability = json!({"type":"string","enum":["channel.read","channel.post","task.create","task.dispatch","review.request","feedback.submit"]});
    let caps =
        json!({"type":"array","minItems":1,"maxItems":6,"uniqueItems":true,"items":capability});
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert("ServerAgentMetadata".into(),json!({"type":"object","additionalProperties":false,"required":["id","name","ownerPrincipalId","providerType","sessionRef","expiresAt","revoked","capabilities"],"properties":{"id":{"type":"string"},"name":{"type":"string"},"ownerPrincipalId":{"type":"string"},"providerType":{"type":["string","null"]},"sessionRef":{"type":["string","null"]},"expiresAt":{"type":"integer","format":"int64","description":"Unix seconds"},"revoked":{"type":"boolean"},"capabilities":caps}}));
    schemas.insert("ServerAgentList".into(),json!({"type":"object","required":["agents"],"properties":{"agents":{"type":"array","items":{"$ref":"#/components/schemas/ServerAgentMetadata"}}}}));
    schemas.insert("ServerAgentCreate".into(),json!({"type":"object","additionalProperties":false,"required":["name","expiresAt","capabilities"],"properties":{"name":{"type":"string","minLength":1,"description":"At most 200 UTF-8 bytes; no control characters."},"providerType":{"type":["string","null"],"description":"If provided, nonempty, at most 128 UTF-8 bytes; no control characters."},"sessionRef":{"type":["string","null"],"description":"If provided, nonempty, at most 512 UTF-8 bytes; requires providerType and no control characters."},"expiresAt":{"type":"integer","format":"int64","description":"Unix seconds, strictly in the future and at most 365 days ahead."},"capabilities":caps},"allOf":[{"if":{"required":["sessionRef"],"properties":{"sessionRef":{"type":"string"}}},"then":{"required":["providerType"],"properties":{"providerType":{"type":"string"}}}}]}));
    schemas.insert("ServerAgentCreated".into(),json!({"type":"object","required":["agent","token"],"properties":{"agent":{"$ref":"#/components/schemas/ServerAgentMetadata"},"token":{"type":"string","pattern":"^pha1_","description":"Secret returned once; do not log or place in URLs."}}}));
    schemas.insert(
        "ServerAgentRevoked".into(),
        json!({"type":"object","required":["revoked"],"properties":{"revoked":{"const":true}}}),
    );
    schemas.insert("ServerAgentError".into(),json!({"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"const":"requestRejected"}}}}}));
    let prefix = "/api/v1/tenants/{tenantId}/agents";
    for (suffix, method, id, status, response, request) in [
        (
            "",
            "get",
            "listServerAgents",
            "200",
            "ServerAgentList",
            None,
        ),
        (
            "",
            "post",
            "createServerAgent",
            "201",
            "ServerAgentCreated",
            Some("ServerAgentCreate"),
        ),
        (
            "/{agentId}/revoke",
            "post",
            "revokeServerAgent",
            "200",
            "ServerAgentRevoked",
            None,
        ),
    ] {
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":[{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}],"description":if method == "get" {"User cookie session only; returns owned Agents, or all Agents for a tenant admin. Authorization headers are rejected."} else {"User cookie session only and exactly one trusted Origin; Authorization headers are rejected. Revoke is allowed to the owner or tenant admin."},"responses":{(status):{"description":"Success","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{response}")}}}}}});
        let statuses: &[&str] = match id {
            "listServerAgents" => &["400", "401", "403", "503"],
            "createServerAgent" => &["400", "401", "403", "413", "415", "503"],
            _ => &["400", "401", "403", "404", "503"],
        };
        for code in statuses {
            op["responses"][*code] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"$ref":"#/components/schemas/ServerAgentError"}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string"}});
        for (code, response) in op["responses"].as_object_mut().unwrap() {
            response["headers"] = json!({"Cache-Control":{"required":code != "400","schema":{"type":"string","const":"no-store"},"description":"Handler responses use no-store; Axum path rejection may omit it."}});
        }
        if let Some(request) = request {
            op["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{request}")}}}});
        }
        doc["paths"][format!("{prefix}{suffix}")][method] = op;
    }
}
