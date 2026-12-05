//! Owner-only Node maintenance status; a count is an idle proof only while the
//! caller holds the separate host-wide exclusive update lease.
use serde_json::{Value, json};

pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert(
        "NodeUpdateStatus".into(),
        json!({
            "type":"object", "additionalProperties":false,
            "required":["protocol","processId","hostId","blockers"],
            "properties":{
                "protocol":{"type":"string","const":"host-activity-v1"},
                "processId":{"type":"integer","minimum":1},
                "hostId":{"type":"string","minLength":1},
                "blockers":{"type":"integer","minimum":0}
            }
        }),
    );
    schemas.insert("NodeUpdateUnavailable".into(), json!({
        "type":"object", "required":["error"],
        "properties":{"error":{"type":"object","required":["code"],"properties":{"code":{"type":"string","enum":["clientUpdateUnsupported","clientUpdateUnavailable"]}}}}
    }));
    doc["paths"]["/api/v1/node/update-status"]["get"] = json!({
        "operationId":"getNodeUpdateStatus", "x-pharos-role":"node", "x-pharos-schema-status":"complete",
        "security":[{"PharosOwnerBearer":[]}],
        "description":"Owner-only snapshot. An idle count proves quiescence only while the caller holds the host-wide exclusive update lease.",
        "responses":{
            "200":{"description":"Activity snapshot","headers":{"Cache-Control":{"required":true,"schema":{"type":"string","const":"no-store"}}},"content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeUpdateStatus"}}}},
            "401":{"description":"Owner bearer rejected","content":{"application/json":{"schema":{"type":"object","required":["error"],"properties":{"error":{"type":"object","required":["code","message"],"properties":{"code":{"type":"string","const":"unauthorized"},"message":{"type":"string"}}}}}}}},
            "503":{"description":"Status unavailable","content":{"application/json":{"schema":{"$ref":"#/components/schemas/NodeUpdateUnavailable"}}}}
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn update_status_is_node_only_and_owner_authorized() {
        let path = "/api/v1/node/update-status";
        let node = crate::openapi_json();
        let op = &node["paths"][path]["get"];
        assert_eq!(op["operationId"], "getNodeUpdateStatus");
        assert_eq!(op["x-pharos-schema-status"], "complete");
        assert_eq!(
            op["security"],
            serde_json::json!([{"PharosOwnerBearer":[]}])
        );
        let schema = &node["components"]["schemas"]["NodeUpdateStatus"];
        assert_eq!(schema["properties"]["processId"]["minimum"], 1);
        assert_eq!(schema["properties"]["blockers"]["minimum"], 0);
        assert_eq!(schema["properties"]["hostId"]["minLength"], 1);
        assert_eq!(
            node["components"]["schemas"]["NodeUpdateUnavailable"]["properties"]["error"]["properties"]
                ["code"]["enum"],
            serde_json::json!(["clientUpdateUnsupported", "clientUpdateUnavailable"])
        );
        assert_eq!(
            op["responses"]["401"]["content"]["application/json"]["schema"]["properties"]["error"]
                ["properties"]["code"]["const"],
            "unauthorized"
        );
        assert!(crate::server_openapi_json()["paths"].get(path).is_none());
    }
}
