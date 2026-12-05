//! Shared request contract for owner and Server-routed Session creation.
use serde_json::{json, Value};

pub(super) fn install(doc: &mut Value, server: bool) {
    let schemas = doc["components"]["schemas"].as_object_mut().expect("schemas");
    let opt_string = if server { json!({"type":["string","null"]}) } else { json!({"type":"string","nullable":true}) };
    let mut provider = json!({"type":"string","enum":["codex","dsh","agy","gemini","antigravity","gemini-cli","cursor","cursor-acp","acp","grokbot","claude","opencode",null]});
    if server { provider["type"] = json!(["string","null"]); } else { provider["nullable"] = json!(true); }
    let null_target = if server { json!({"type":"null"}) } else { json!({"type":"object","nullable":true,"enum":[null]}) };
    schemas.insert("CreateSessionRequest".into(), json!({
        "type":"object", "additionalProperties":false,
        "description":"workspacePath and projectPath are aliases; provider and agentType are aliases. Supplying both names of an alias is rejected. When workspacePath and target are both present, their paths must match. Node accepts only its local host ID or local. Server-routed creation accepts omitted hostId or local.",
        "properties":{
            "workspacePath":{"type":"string"}, "projectPath":{"type":"string","deprecated":true},
            "hostId":opt_string, "provider":provider, "agentType":provider,
            "providerInstanceId":opt_string, "agentPreset":opt_string,
            "permissionPreset":opt_string, "mode":opt_string,
            "model":opt_string,
            "target":{"oneOf":[
                {"type":"object","additionalProperties":false,"required":["kind","path"],"properties":{"kind":{"type":"string","enum":["directory"]},"path":{"type":"string"}}},
                {"type":"object","additionalProperties":false,"required":["kind","repo","path"],"properties":{"kind":{"type":"string","enum":["worktree"]},"repo":{"type":"string"},"path":{"type":"string"},"baseBranch":opt_string,"branchName":opt_string}},
                null_target
            ]}
        }
    }));
    if server {
        schemas.insert("NodeSessionCreateRequest".into(), json!({"allOf":[
            {"$ref":"#/components/schemas/CreateSessionRequest"},
            {"oneOf":[{"required":["provider"],"properties":{"provider":{"type":"string"}}},{"required":["agentType"],"properties":{"agentType":{"type":"string"}}}]}
        ]}));
    } else {
        doc["paths"]["/api/v1/sessions"]["post"]["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":{"$ref":"#/components/schemas/CreateSessionRequest"}}}});
        for path in ["/api/v1/hosts/{hostId}/agents", "/api/v1/hosts/{hostId}/fs", "/api/v1/hosts/{hostId}/worktrees"] {
            doc["paths"][path]["get"]["description"] = json!("On a Node, only the local owner is available; owner authentication is required. Agent presence does not establish provider login.");
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{openapi_json, server_openapi_json, CreateSessionRequest};
    use serde_json::json;

    #[test]
    fn documents_shared_request_and_runtime_aliases() {
        let node = openapi_json();
        let server = server_openapi_json();
        let schema = &node["components"]["schemas"]["CreateSessionRequest"];
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(node["paths"]["/api/v1/sessions"]["post"]["requestBody"]["content"]["application/json"]["schema"]["$ref"], "#/components/schemas/CreateSessionRequest");
        assert_eq!(server["components"]["schemas"]["NodeSessionCreateRequest"]["allOf"][0]["$ref"], "#/components/schemas/CreateSessionRequest");
        assert_eq!(server["paths"]["/api/v1/tenants/{tenant}/nodes/{nodeId}/sessions"]["post"]["x-pharos-schema-status"], "incomplete");
        let worktree = &schema["properties"]["target"]["oneOf"][1];
        assert_eq!(worktree["required"], json!(["kind","repo","path"]));
        let server_schema = &server["components"]["schemas"]["CreateSessionRequest"];
        fn has_key(v: &serde_json::Value, key: &str) -> bool {
            match v { serde_json::Value::Object(o) => o.contains_key(key) || o.values().any(|v| has_key(v, key)), serde_json::Value::Array(a) => a.iter().any(|v| has_key(v, key)), _ => false }
        }
        assert!(!has_key(server_schema, "not"));
        assert!(!has_key(server_schema, "nullable"));
        assert_eq!(server_schema["properties"]["provider"]["type"], json!(["string","null"]));
        assert_eq!(server_schema["properties"]["hostId"]["type"], json!(["string","null"]));
        assert_eq!(server_schema["properties"]["target"]["oneOf"][2]["type"], "null");
        assert_eq!(schema["properties"]["target"]["oneOf"][2]["enum"], json!([null]));
        assert!(serde_json::from_value::<CreateSessionRequest>(json!({"target":{}})).is_err());
        assert!(serde_json::from_value::<CreateSessionRequest>(json!({"target":null,"provider":null})).is_ok());
        assert!(serde_json::from_value::<CreateSessionRequest>(json!({"agentType":"codex","projectPath":"/repo"})).is_ok());
        assert!(serde_json::from_value::<CreateSessionRequest>(json!({"title":"ignored"})).is_err());
        assert!(serde_json::from_value::<CreateSessionRequest>(json!({"target":{"kind":"worktree","repo":"/repo"}})).is_err());
    }
}
