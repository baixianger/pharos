//! Explicit tenant Node and session directory; pending HTTP evidence and integration.
use serde_json::{Value, json};
pub(super) fn install(doc: &mut Value) {
    let s = doc["components"]["schemas"].as_object_mut().unwrap();
    s.insert("ServerDirectoryPresenceInput".into(),json!({"type":"object","additionalProperties":false,"required":["displayName"],"properties":{"displayName":{"type":"string","minLength":1,"description":"No control characters; at most 200 UTF-8 bytes."}}}));
    s.insert("ServerDirectorySessionInput".into(),json!({"type":"object","additionalProperties":false,"required":["name","providerType","projectRef","channelIds"],"properties":{"name":{"type":"string","minLength":1,"description":"No control characters; at most 200 UTF-8 bytes."},"providerType":{"type":["string","null"],"minLength":1,"description":"If present and non-null, nonempty, no control characters and at most 128 UTF-8 bytes."},"projectRef":{"type":["string","null"],"pattern":"^[A-Za-z0-9_.~-]+$","maxLength":128},"channelIds":{"type":"array","uniqueItems":true,"maxItems":100,"items":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_.~-]+$"}}}}));
    s.insert("ServerDirectoryNode".into(),json!({"type":"object","required":["nodeId","displayName","ownerPrincipalId","presence","lastSeenAt"],"properties":{"nodeId":{"type":"string"},"displayName":{"type":"string"},"ownerPrincipalId":{"type":"string"},"presence":{"enum":["unknown","recent","stale"]},"lastSeenAt":{"type":["integer","null"],"format":"int64"}}}));
    s.insert("ServerDirectorySession".into(),json!({"type":"object","required":["sessionRef","nodeId","name","providerType","projectRef","ownerPrincipalId","channelIds","presence","lastSeenAt"],"properties":{"sessionRef":{"type":"string"},"nodeId":{"type":"string"},"name":{"type":"string"},"providerType":{"type":["string","null"]},"projectRef":{"type":["string","null"]},"ownerPrincipalId":{"type":"string"},"channelIds":{"type":"array","items":{"type":"string"}},"presence":{"enum":["unknown","recent","stale"]},"lastSeenAt":{"type":["integer","null"],"format":"int64"}}}));
    let base = "/api/v1/tenants/{tenantId}";
    for (suffix, method, id, node, request, response) in [
        (
            "/nodes",
            "get",
            "listServerDirectoryNodes",
            false,
            "none",
            "nodes",
        ),
        (
            "/nodes/me/presence",
            "put",
            "publishServerNodePresence",
            true,
            "ServerDirectoryPresenceInput",
            "ok",
        ),
        (
            "/nodes/me/sessions/{sessionRef}",
            "put",
            "publishServerDirectorySession",
            true,
            "ServerDirectorySessionInput",
            "session",
        ),
        (
            "/nodes/me/sessions/{sessionRef}",
            "delete",
            "removeServerDirectorySession",
            true,
            "none",
            "removed",
        ),
        (
            "/sessions",
            "get",
            "listServerDirectorySessions",
            false,
            "none",
            "sessions",
        ),
    ] {
        let body = match response {
            "ok" => json!({"type":"object","required":["ok"],"properties":{"ok":{"const":true}}}),
            "removed" => {
                json!({"type":"object","required":["removed"],"properties":{"removed":{"const":true}}})
            }
            "session" => {
                json!({"type":"object","required":["session"],"properties":{"session":{"$ref":"#/components/schemas/ServerDirectorySession"}}})
            }
            "nodes" => {
                json!({"type":"object","required":["nodes"],"properties":{"nodes":{"type":"array","items":{"$ref":"#/components/schemas/ServerDirectoryNode"}}}})
            }
            _ => {
                json!({"type":"object","required":["sessions"],"properties":{"sessions":{"type":"array","items":{"$ref":"#/components/schemas/ServerDirectorySession"}}}})
            }
        };
        let sec = if node {
            json!([{"NodeCredential":[]}])
        } else {
            json!([{"ServerSessionCookie":[]},{"ServerSecureSessionCookie":[]}])
        };
        let mut op = json!({"operationId":id,"x-pharos-role":"server","x-pharos-schema-status":"incomplete","security":sec,"description":"Explicit directory metadata only; execution remains on the Node. Node writes require the currently bound Node bearer and reject Cookie. User reads require one current User cookie and reject Authorization; visibility reflects current owner and Channel membership.","responses":{"200":{"description":"Success","content":{"application/json":{"schema":body}}}}});
        for (status, code) in [
            ("400", "invalidRequest"),
            ("401", "unauthorized"),
            ("403", "forbidden"),
            ("503", "unavailable"),
        ] {
            op["responses"][status] = json!({"description":"Request rejected","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"const":code}}}}}}}});
        }
        op["responses"]["400"]["content"]["text/plain"] = json!({"schema":{"type":"string","description":"Framework path extraction rejection."}});
        for (status, r) in op["responses"].as_object_mut().unwrap() {
            r["headers"] =
                json!({"Cache-Control":{"required":status!="400","schema":{"const":"no-store"}}});
        }
        if request != "none" {
            op["requestBody"] = json!({"required":true,"description":"Exactly one application/json Content-Type; at most 16384 bytes.","content":{"application/json":{"schema":{"$ref":format!("#/components/schemas/{request}")}}}});
        }
        if suffix.contains("{sessionRef}") {
            op["parameters"] = json!([{"name":"sessionRef","in":"path","required":true,"schema":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_.~-]+$"}}]);
        }
        doc["paths"][format!("{base}{suffix}")][method] = op;
    }
}
