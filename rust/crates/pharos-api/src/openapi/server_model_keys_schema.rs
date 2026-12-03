//! Tenant model keys, monthly usage and provider disclosure (ADR-0012).
//! Handlers: `pharos-server-http/src/model_keys_manage.rs`.
use serde_json::{json, Value};

pub(super) fn install(doc: &mut Value) {
    let schemas = doc["components"]["schemas"].as_object_mut().unwrap();
    schemas.insert(
        "ServerModelKeyCreateRequest".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["provider", "label", "secret"],
            "properties": {
                "provider": {"type": "string", "minLength": 1, "maxLength": 64, "description": "Must be one of the providers listed by listModelProviders."},
                "label": {"type": "string", "minLength": 1, "maxLength": 128},
                "secret": {"type": "string", "minLength": 1, "maxLength": 4096, "description": "The provider API key. Accepted once and never returned."}
            }
        }),
    );
    schemas.insert(
        "ServerModelKeyCreated".into(),
        json!({
            "type": "object",
            "required": ["keyId", "provider", "label"],
            "properties": {
                "keyId": {"type": "string"},
                "provider": {"type": "string"},
                "label": {"type": "string"}
            }
        }),
    );
    schemas.insert(
        "ServerModelKeySummary".into(),
        json!({
            "type": "object",
            "required": ["keyId", "provider", "label", "createdAt", "revoked"],
            "properties": {
                "keyId": {"type": "string"},
                "provider": {"type": "string"},
                "label": {"type": "string"},
                "createdAt": {"type": "integer"},
                "revoked": {"type": "boolean"}
            }
        }),
    );
    schemas.insert(
        "ServerModelKeyList".into(),
        json!({
            "type": "object",
            "required": ["keys"],
            "properties": {
                "keys": {"type": "array", "items": {"$ref": "#/components/schemas/ServerModelKeySummary"}}
            }
        }),
    );
    schemas.insert(
        "ServerModelUsage".into(),
        json!({
            "type": "object",
            "required": ["month", "plan", "usage", "platformTurnLimit"],
            "properties": {
                "month": {"type": "string", "pattern": "^[0-9]{4}-[0-9]{2}$", "description": "UTC calendar month."},
                "plan": {"type": "string", "enum": ["free", "paid"], "description": "Read-only; set by the operator through billing."},
                "usage": {
                    "type": "object",
                    "required": ["runs", "turns", "inputTokens", "outputTokens"],
                    "properties": {
                        "runs": {"type": ["integer", "null"], "description": "Unknown until complete consumption accounting is available"},
                        "turns": {"type": "integer", "description": "Reserved quota turns for metered calls; unmetered operator-key calls are excluded"},
                        "inputTokens": {"type": ["integer", "null"], "description": "Unknown until complete consumption accounting is available"},
                        "outputTokens": {"type": ["integer", "null"], "description": "Unknown until complete consumption accounting is available"}
                    }
                },
                "platformTurnLimit": {"type": ["integer", "null"], "description": "Monthly model-turn limit when using the platform key on a paid plan; null on a free plan. Own keys are never limited. The value is an operator system parameter."}
            }
        }),
    );
    schemas.insert(
        "ServerModelProviderList".into(),
        json!({
            "type": "object",
            "required": ["providers"],
            "properties": {
                "providers": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["name", "endpoint"],
                        "properties": {
                            "name": {"type": "string"},
                            "endpoint": {"type": "string", "description": "Fixed HTTPS endpoint model requests are sent to."}
                        }
                    }
                }
            }
        }),
    );

    let human_security = json!([
        {"ServerSessionCookie": []},
        {"ServerSecureSessionCookie": []},
        {"ServerUserBearer": []}
    ]);
    let err_responses = || {
        json!({
            "400": {"description":"Invalid request","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "401": {"description":"Unauthorized","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "403": {"description":"Forbidden (including Agent/SuperAgent bearer tokens, and non-admin members for key management)","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "404": {"description":"Not found","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "409": {"description":"Conflict, or the tenant already holds the maximum number of active keys","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}},
            "503": {"description":"Unavailable","content":{"application/json":{"schema":{"$ref":"#/components/schemas/HostedError"}}}}
        })
    };
    let path_param = |name: &str| json!({"name": name, "in": "path", "required": true, "schema": {"type": "string"}});
    let origin_param = || json!({"name": "Origin", "in": "header", "required": true, "schema": {"type": "string"}});

    let base = "/api/v1/tenants/{tenantId}";

    let mut create = json!({
        "operationId": "createServerModelKey",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Tenant owner or admin only (Agents rejected with 403). Stores a tenant's own model API key encrypted; the key is never returned.",
        "parameters": [path_param("tenantId"), origin_param()],
        "requestBody": {"required": true, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerModelKeyCreateRequest"}}}},
        "responses": err_responses()
    });
    create["responses"]["201"] = json!({"description": "Created", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerModelKeyCreated"}}}});
    doc["paths"][format!("{base}/model-keys")]["post"] = create;

    let mut list = json!({
        "operationId": "listServerModelKeys",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Tenant owner or admin only. Lists key ids, providers, labels and revocation state; never the keys.",
        "parameters": [path_param("tenantId")],
        "responses": err_responses()
    });
    list["responses"]["200"] = json!({"description": "Success", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerModelKeyList"}}}});
    doc["paths"][format!("{base}/model-keys")]["get"] = list;

    let mut revoke = json!({
        "operationId": "revokeServerModelKey",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": human_security,
        "description": "Tenant owner or admin only. Revokes a key and erases its stored ciphertext.",
        "parameters": [path_param("tenantId"), path_param("keyId"), origin_param()],
        "responses": err_responses()
    });
    revoke["responses"]["204"] = json!({"description": "Revoked; empty body."});
    doc["paths"][format!("{base}/model-keys/{{keyId}}")]["delete"] = revoke;

    let mut usage = json!({
        "operationId": "getServerModelUsage",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "complete",
        "security": human_security,
        "description": "Any human tenant member. Current UTC month usage and the read-only plan.",
        "parameters": [path_param("tenantId")],
        "responses": err_responses()
    });
    usage["responses"]["200"] = json!({"description": "Success", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerModelUsage"}}}});
    doc["paths"][format!("{base}/model-usage")]["get"] = usage;

    doc["paths"]["/api/v1/model-providers"]["get"] = json!({
        "operationId": "listModelProviders",
        "x-pharos-role": "server",
        "x-pharos-schema-status": "incomplete",
        "security": [],
        "description": "Public disclosure of the providers a tenant key can be used with and the fixed endpoints requests are sent to (ADR-0012).",
        "parameters": [],
        "responses": {
            "200": {"description": "Success", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ServerModelProviderList"}}}}
        }
    });
}
