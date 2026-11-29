//! Typed Node OpenAPI schemas for iOS v1 priority ops (`docs/ios/api-requests.md` P0).
//! Hand-built until utoipa migration; marks operations complete when responses are typed.
use serde_json::{Value, json};

fn ensure_components(doc: &mut Value) {
    if doc.get("components").is_none() {
        doc["components"] = json!({"schemas": {}});
    }
    if doc["components"].get("schemas").is_none() {
        doc["components"]["schemas"] = json!({});
    }
}

fn json_content(schema: Value, description: &str) -> Value {
    json!({
        "description": description,
        "content": {
            "application/json": {
                "schema": schema
            }
        }
    })
}

fn json_ref(name: &str, description: &str) -> Value {
    json_content(json!({ "$ref": format!("#/components/schemas/{name}") }), description)
}

pub(super) fn install(doc: &mut Value) {
    ensure_components(doc);
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();

    schemas.insert(
        "SessionActivityStatus".into(),
        json!({
            "type": "string",
            "enum": ["idle", "working", "needsHuman", "stopped", "unknown"],
            "description": "Session activity status on the Node list/detail surfaces (ADR-0016 overlay may rewrite status for display)."
        }),
    );
    schemas.insert(
        "SessionSummary".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["sessionId", "machineId", "agentType", "workspacePath", "title", "status", "updatedAt", "avatarSeed", "archived"],
            "properties": {
                "sessionId": {"type": "string"},
                "machineId": {"type": "string"},
                "agentType": {"type": "string"},
                "workspacePath": {"type": "string"},
                "title": {"type": "string"},
                "status": {"$ref": "#/components/schemas/SessionActivityStatus"},
                "latestMessagePreview": {"type": ["string", "null"]},
                "updatedAt": {"type": "string", "description": "RFC3339 timestamp"},
                "avatarSeed": {"type": "string"},
                "inventoryStale": {"type": ["boolean", "null"]},
                "connectionRoute": {"type": ["string", "null"]},
                "archived": {"type": "boolean"},
                "archivedAt": {"type": ["string", "null"]},
                "provenance": {"type": ["string", "null"], "description": "live | discovered | both"},
                "nativeId": {"type": ["string", "null"]},
                "resumeCommand": {"type": ["string", "null"]},
                "model": {"type": ["string", "null"]},
                "tokensUsed": {"type": ["integer", "null"], "format": "int64", "minimum": 0}
            },
            "description": "Wire SessionSummary. Context fill percent is not on this object; use GET /api/v1/sessions/status?sessionId=… (AgentStatusResponse.contextPercent)."
        }),
    );
    schemas.insert(
        "PendingApprovalItem".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["approvalId", "sessionId", "kind", "state", "createdAt", "expiresAt", "withdrawn"],
            "properties": {
                "approvalId": {"type": "string"},
                "sessionId": {"type": "string"},
                "native": {"type": "object", "additionalProperties": true, "description": "NativeRef correlation (method + provider ids)"},
                "kind": {"type": "object", "additionalProperties": true, "description": "ApprovalKind tagged union (toolPermission | structuredQuestionnaire)"},
                "availableChoices": {"type": ["array", "null"], "items": {"type": "string"}},
                "state": {"type": "string", "enum": ["pending", "resolved", "expired"]},
                "createdAt": {"type": "string", "description": "RFC3339"},
                "expiresAt": {"type": "string", "description": "RFC3339"},
                "revision": {"type": ["integer", "null"], "format": "int64", "minimum": 0},
                "fingerprint": {"type": ["string", "null"]},
                "deliveryState": {"type": ["string", "null"]},
                "withdrawn": {"type": "boolean"},
                "operationId": {"type": ["string", "null"]},
                "decision": {"type": ["string", "null"]},
                "answers": {"type": ["array", "null"], "items": {"type": "object", "additionalProperties": true}}
            }
        }),
    );
    schemas.insert(
        "PendingApprovalListResponse".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["approvals"],
            "properties": {
                "approvals": {
                    "type": "array",
                    "items": {"$ref": "#/components/schemas/PendingApprovalItem"}
                },
                "capabilities": {
                    "type": ["array", "null"],
                    "items": {"type": "object", "additionalProperties": true},
                    "description": "Provider HITL capability flags when advertised"
                }
            }
        }),
    );
    schemas.insert(
        "ResolveApprovalRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["approvalId", "decision"],
            "properties": {
                "approvalId": {"type": "string"},
                "decision": {
                    "type": "string",
                    "enum": ["allowedOnce", "allowedSession", "allowedAlways", "rejected", "cancelled", "skipped"]
                },
                "revision": {"type": ["integer", "null"], "format": "int64", "minimum": 0},
                "fingerprint": {"type": ["string", "null"]},
                "operationId": {"type": ["string", "null"]},
                "questionnaireAnswers": {
                    "type": ["array", "null"],
                    "items": {"type": "object", "additionalProperties": true}
                }
            }
        }),
    );
    schemas.insert(
        "ResolveApprovalResponse".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["ok", "approvalId", "state", "decision", "alreadyResolved"],
            "properties": {
                "ok": {"type": "boolean"},
                "approvalId": {"type": "string"},
                "state": {"type": "string"},
                "decision": {
                    "type": "string",
                    "enum": ["allowedOnce", "allowedSession", "allowedAlways", "rejected", "cancelled", "skipped"]
                },
                "alreadyResolved": {"type": "boolean"}
            }
        }),
    );
    schemas.insert(
        "AgentPresenceSummary".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["provider", "installed", "loggedIn", "capabilities", "probe"],
            "properties": {
                "provider": {"type": "string"},
                "installed": {"type": "boolean"},
                "version": {"type": ["string", "null"]},
                "loggedIn": {"type": "boolean"},
                "authMethod": {"type": ["string", "null"]},
                "capabilities": {"type": "array", "items": {"type": "string"}},
                "probe": {"type": "string"},
                "detail": {"type": ["string", "null"]}
            },
            "description": "Never includes secret token values."
        }),
    );
    schemas.insert(
        "HostDescriptor".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["hostId", "displayName", "roles", "reachable", "isThisHost", "agents"],
            "properties": {
                "hostId": {"type": "string"},
                "displayName": {"type": "string"},
                "hostname": {"type": ["string", "null"]},
                "platform": {"type": ["string", "null"]},
                "arch": {"type": ["string", "null"]},
                "roles": {"type": "array", "items": {"type": "string"}},
                "reachable": {"type": "boolean"},
                "lastSeenAt": {"type": ["string", "null"]},
                "isThisHost": {"type": "boolean"},
                "agents": {
                    "type": "array",
                    "items": {"$ref": "#/components/schemas/AgentPresenceSummary"}
                }
            }
        }),
    );
    schemas.insert(
        "HostListResponse".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["hosts"],
            "properties": {
                "hosts": {
                    "type": "array",
                    "items": {"$ref": "#/components/schemas/HostDescriptor"}
                }
            }
        }),
    );

    // Wire: GET /sessions returns a bare SessionSummary[] (not an envelope).
    if let Some(get) = doc
        .pointer_mut("/paths/~1api~1v1~1sessions/get")
        .and_then(|v| v.as_object_mut())
    {
        get.insert(
            "responses".into(),
            json!({
                "200": json_content(
                    json!({
                        "type": "array",
                        "items": {"$ref": "#/components/schemas/SessionSummary"}
                    }),
                    "SessionSummary[]"
                )
            }),
        );
        get.insert("x-pharos-schema-status".into(), json!("complete"));
        get.insert(
            "description".into(),
            json!("List sessions as a bare array. For contextPercent, call getAgentStatus."),
        );
        get.entry("parameters").or_insert(json!([
            {
                "name": "archived",
                "in": "query",
                "required": false,
                "schema": {"type": "string", "enum": ["false", "true", "only", "all"]},
                "description": "Archived filter; default hides archived."
            }
        ]));
    }

    if let Some(post) = doc
        .pointer_mut("/paths/~1api~1v1~1sessions/post")
        .and_then(|v| v.as_object_mut())
    {
        post.insert(
            "responses".into(),
            json!({
                "200": json_ref("SessionSummary", "SessionSummary"),
                "400": {"description": "invalidRequest"}
            }),
        );
        post.insert("x-pharos-schema-status".into(), json!("complete"));
    }

    if let Some(get) = doc
        .pointer_mut("/paths/~1api~1v1~1sessions~1{sessionId}/get")
        .and_then(|v| v.as_object_mut())
    {
        get.insert(
            "responses".into(),
            json!({
                "200": json_ref("SessionSummary", "SessionSummary"),
                "404": {"description": "sessionNotFound"}
            }),
        );
        get.insert("x-pharos-schema-status".into(), json!("complete"));
    }

    if let Some(get) = doc
        .pointer_mut("/paths/~1api~1v1~1approvals/get")
        .and_then(|v| v.as_object_mut())
    {
        get.insert(
            "responses".into(),
            json!({"200": json_ref("PendingApprovalListResponse", "PendingApprovalListResponse")}),
        );
        get.insert("x-pharos-schema-status".into(), json!("complete"));
    }

    if let Some(post) = doc
        .pointer_mut("/paths/~1api~1v1~1sessions~1{sessionId}~1approval/post")
        .and_then(|v| v.as_object_mut())
    {
        post.insert(
            "requestBody".into(),
            json!({
                "required": true,
                "content": {
                    "application/json": {
                        "schema": {"$ref": "#/components/schemas/ResolveApprovalRequest"}
                    }
                }
            }),
        );
        post.insert(
            "responses".into(),
            json!({
                "200": json_ref("ResolveApprovalResponse", "ResolveApprovalResponse"),
                "404": {"description": "approvalNotFound | sessionNotFound"},
                "409": {"description": "conflict"}
            }),
        );
        post.insert("x-pharos-schema-status".into(), json!("complete"));
    }

    if let Some(get) = doc
        .pointer_mut("/paths/~1api~1v1~1hosts/get")
        .and_then(|v| v.as_object_mut())
    {
        get.insert(
            "responses".into(),
            json!({"200": json_ref("HostListResponse", "HostListResponse")}),
        );
        get.insert("x-pharos-schema-status".into(), json!("complete"));
    }

    if let Some(get) = doc
        .pointer_mut("/paths/~1api~1v1~1hosts~1{hostId}/get")
        .and_then(|v| v.as_object_mut())
    {
        get.insert(
            "responses".into(),
            json!({
                "200": json_ref("HostDescriptor", "HostDescriptor"),
                "404": {"description": "hostNotFound"}
            }),
        );
        get.insert("x-pharos-schema-status".into(), json!("complete"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ios_p0_ops_are_typed_and_complete() {
        let mut doc = crate::openapi_json();
        // Re-install is idempotent via openapi_json already calling install.
        let _ = &mut doc;
        for (path, method, id) in [
            ("/api/v1/sessions", "get", "listSessions"),
            ("/api/v1/sessions/{sessionId}", "get", "getSession"),
            ("/api/v1/approvals", "get", "listPendingApprovals"),
            (
                "/api/v1/sessions/{sessionId}/approval",
                "post",
                "resolveApproval",
            ),
            ("/api/v1/hosts", "get", "listHosts"),
            ("/api/v1/hosts/{hostId}", "get", "getHost"),
        ] {
            let op = &doc["paths"][path][method];
            assert_eq!(op["operationId"], id, "{path} {method}");
            assert_eq!(op["x-pharos-schema-status"], "complete", "{id}");
            let status_200 = &op["responses"]["200"];
            assert!(
                status_200["content"]["application/json"]["schema"].is_object(),
                "{id} missing typed 200 schema"
            );
        }
        assert!(doc["components"]["schemas"]["SessionSummary"].is_object());
        assert!(doc["components"]["schemas"]["HostDescriptor"].is_object());
        assert!(doc["components"]["schemas"]["PendingApprovalListResponse"].is_object());
    }

    #[test]
    fn finalize_strips_json_schema_not() {
        let doc = crate::server_openapi_json();
        fn has_not(v: &Value) -> bool {
            match v {
                Value::Object(m) => m.contains_key("not") || m.values().any(has_not),
                Value::Array(a) => a.iter().any(has_not),
                _ => false,
            }
        }
        assert!(!has_not(&doc), "server OpenAPI must not emit JSON Schema `not`");
    }
}
