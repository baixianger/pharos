//! Owner/Node ADR-0016 display-status HTTP surface.
use serde_json::{Value, json};

pub(super) fn install(doc: &mut Value) {
    if doc.get("components").is_none() {
        doc["components"] = json!({"schemas": {}});
    }
    if doc["components"].get("schemas").is_none() {
        doc["components"]["schemas"] = json!({});
    }
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();

    schemas.insert(
        "AgentDisplayState".into(),
        json!({
            "type": "string",
            "enum": ["idle", "working", "waiting_human", "offline", "unknown"],
            "description": "ADR-0016 five-state display enum. Never used for authorization or delivery."
        }),
    );
    schemas.insert(
        "AgentStatusReport".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["vendorSessionId", "state"],
            "properties": {
                "vendorSessionId": {"type": "string", "minLength": 1, "maxLength": 256},
                "state": {"$ref": "#/components/schemas/AgentDisplayState"},
                "hookEventName": {"type": "string", "maxLength": 128},
                "vendor": {"type": "string"},
                "usedTokens": {"type": "integer", "format": "int64", "minimum": 0},
                "contextWindow": {"type": "integer", "format": "int64", "minimum": 0}
            },
            "description": "Hook intake body. Optional usedTokens/contextWindow are display-only; omit either for unknown. Must not include prompt, tool parameters, or tool output."
        }),
    );
    schemas.insert(
        "AgentStatusResponse".into(),
        json!({
            "type": "object",
            "required": ["accepted"],
            "properties": {
                "accepted": {"type": "boolean"},
                "reason": {"type": "string", "enum": ["unbound", "rate_limited", "unknown"]},
                "coalesced": {"type": "boolean"},
                "sessionId": {"type": "string"},
                "vendorSessionId": {"type": "string"},
                "state": {"$ref": "#/components/schemas/AgentDisplayState"},
                "displayState": {"$ref": "#/components/schemas/AgentDisplayState"},
                "observedAtMs": {"type": "integer", "format": "int64"},
                "hookEventName": {"type": "string"},
                "contextUsedTokens": {"type": "integer", "format": "int64", "minimum": 0},
                "contextWindowTokens": {"type": "integer", "format": "int64", "minimum": 0},
                "contextPercent": {"type": "integer", "minimum": 0, "maximum": 100}
            }
        }),
    );
    schemas.insert(
        "OutboundAgentStatusItem".into(),
        json!({
            "type": "object",
            "required": ["sessionId", "state", "observedAtMs"],
            "properties": {
                "sessionId": {"type": "string"},
                "state": {"$ref": "#/components/schemas/AgentDisplayState"},
                "observedAtMs": {"type": "integer", "format": "int64"},
                "contextUsedTokens": {"type": "integer", "format": "int64", "minimum": 0},
                "contextWindowTokens": {"type": "integer", "format": "int64", "minimum": 0},
                "contextPercent": {"type": "integer", "minimum": 0, "maximum": 100}
            }
        }),
    );
    schemas.insert(
        "OutboundAgentStatusList".into(),
        json!({
            "type": "object",
            "required": ["items"],
            "properties": {
                "items": {
                    "type": "array",
                    "items": {"$ref": "#/components/schemas/OutboundAgentStatusItem"}
                }
            }
        }),
    );

    doc["paths"]["/api/v1/sessions/status"] = json!({
        "post": {
            "operationId": "reportAgentStatus",
            "x-pharos-role": "node",
            "x-pharos-schema-status": "complete",
            "description": "ADR-0016 display-status intake. Resolves vendorSessionId via Session native_id; unbound reports are dropped (accepted=false). Coalesce ~1s; Node rate limit applies. Display-only.",
            "requestBody": {
                "required": true,
                "content": {"application/json": {"schema": {"$ref": "#/components/schemas/AgentStatusReport"}}}
            },
            "responses": {
                "200": {
                    "description": "Acceptance / drop / coalesce outcome",
                    "content": {"application/json": {"schema": {"$ref": "#/components/schemas/AgentStatusResponse"}}}
                },
                "400": {"description": "invalidRequest"}
            }
        },
        "get": {
            "operationId": "getAgentStatus",
            "x-pharos-role": "node",
            "x-pharos-schema-status": "complete",
            "description": "Read latest local display status. Non-offline observations older than ~2 minutes overlay as unknown.",
            "parameters": [
                {"name": "sessionId", "in": "query", "required": false, "schema": {"type": "string"}},
                {"name": "vendorSessionId", "in": "query", "required": false, "schema": {"type": "string"}}
            ],
            "responses": {
                "200": {
                    "description": "Current observation or unknown",
                    "content": {"application/json": {"schema": {"$ref": "#/components/schemas/AgentStatusResponse"}}}
                },
                "400": {"description": "sessionId or vendorSessionId required"}
            }
        }
    });

    doc["paths"]["/api/v1/sessions/status/outbound"] = json!({
        "get": {
            "operationId": "drainOutboundAgentStatus",
            "x-pharos-role": "node",
            "x-pharos-schema-status": "complete",
            "description": "Drain accepted observations for Node→Server agentStatus WSS sync. Destructive read (queue drain).",
            "responses": {
                "200": {
                    "description": "Pending outbound items",
                    "content": {"application/json": {"schema": {"$ref": "#/components/schemas/OutboundAgentStatusList"}}}
                }
            }
        }
    });
}
